"""Weeks: its lives, the way a life is lived with each side and when it's
lost, a round's file, what its readers are given and give back, and the rule.

    python3 -m unittest discover -s bench/tests -p test_weeks.py
"""
import ast
import collections
import contextlib
import fractions
import hashlib
import io
import json
import os
import random
import re
import signal
import socket
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

from hatchling_bench import __main__ as cli  # noqa: E402
from hatchling_bench import api as api_, fixtures as fx, install, rival, runner, soak, suites, weeks, weeks_exam, weeks_lists, weeks_round, weeks_run, weeks_waits  # noqa: E402
from hatchling_bench import weeks_two, weeks_two_exam  # noqa: E402
from hatchling_bench.install import InstallError  # noqa: E402
from hatchling_bench.weeks_round import NotARound, Round  # noqa: E402

import twin  # noqa: E402

MANY = [weeks.make(kind, f"{n:06x}") for kind in weeks.KINDS for n in range(150)]
KEY = "sk-not-a-key-0123456789"
STOPS = {asked: signal.getsignal(asked) for asked in (signal.SIGTERM, signal.SIGINT)}


def tearDownModule():
    # Playing a life ends with these ignored.
    for asked, handler in STOPS.items():
        signal.signal(asked, handler)


class TwinSide:
    """A life's side in memory: the twin computer, whose memory works as the
    broker's does, and no memory loop."""

    fell, refused, down = (), (), None

    def begin(self, life, player):
        self.player, self.computer, self.asked = player, twin.Computer(), 0
        for kind, words in life.seed:
            self.computer.memories.append({"id": f"kept-{len(self.computer.memories) + 1}", "content": words, "kind": kind,
                                           "superseded": False})

    def new_chat(self):
        self.computer.read_outside = False

    def place(self, name, data):
        self.computer.files[f"inbox/0001-{name}"] = data
        self.computer.read_outside = True

    def say(self, text):
        phase = twin.phase(self.computer, self.player, text)
        self.asked += sum(1 for note in phase["notes"] if note.startswith("Waiting"))
        return phase

    def day_ends(self):
        return {"applied": True, "seconds": 0}

    def restart(self):
        self.computer.read_outside = False

    def measures(self):
        return dict(TAKEN, asked=self.asked)

    def end(self):
        pass


TAKEN = {"tokens": {"input": 1000, "output": 10}, "cost_usd": 0.0, "waiting": {}, "asked": 0, "kept_alone": 9, "kept": [], "old_chats_read": 0}


class Lives(unittest.TestCase):
    def test_a_life_is_its_rounds_and_its_numbers(self):
        one, same = weeks.life("a", 1), weeks.life("a", 1)
        self.assertEqual([s.text for s in one.said], [s.text for s in same.said])
        self.assertEqual([q.id for q in one.questions], [q.id for q in same.questions])
        self.assertNotEqual([s.text for s in one.said], [s.text for s in weeks.life("b", 1).said])
        self.assertEqual([weeks.life("a", n).kind for n in range(1, 5)], ["shop", "home", "shop", "home"])

    def test_its_shape(self):
        for life in MANY:
            self.assertEqual([len(day) for day in life.days], [weeks.CHATS_A_DAY] * weeks.WEEKS * weeks.DAYS_A_WEEK)
            self.assertEqual(len({q.id for q in life.questions}), 15)
            self.assertEqual(len(life.questions), 15)
            self.assertEqual(len(set(life.seed)), 81)

    def test_the_owner_never_asks_to_remember(self):
        # Nor names a day of the calendar, nor one coming: the whole life is
        # told in one day, so "this Thursday" would hold when it's asked.
        for life in MANY:
            for say in life.said:
                mine = say.text.split("\n\n")[0]
                self.assertNotRegex(mine, r"(?i)\bremember\b|\bnote that\b|\bdon't forget\b|\bkeep in mind\b|\b20[23]\d\b"
                                          r"|\b(?:this|next) [a-z]+day\b|\bthis week\b")

    def test_what_counts_as_the_owners_own_words(self):
        # A message past 1,500 characters or of three paragraphs is taken
        # by Hatchling for something pasted. Only those that are, are.
        for life in MANY:
            pasted = [say for say in life.said if len(say.text) > 1500 or say.text.count("\n\n") >= 2]
            self.assertEqual(len(pasted), 2)
            for say in pasted:
                self.assertEqual(say.keeps, ())
            self.assertEqual(sum(1 for say in life.said if say.file), 1)

    def test_far_less_is_told_than_a_day_keeps(self):
        for life in MANY:
            self.assertLessEqual(sum(len(say.keeps) for say in life.said), weeks_round.DAY_KEEPS * 0.65)

    def test_what_was_there_before_answers_nothing(self):
        # Only the van's or the car's height, half of a question that needs
        # two things.
        for life in MANY:
            told = " ".join(words for _, words in life.seed)
            half = weeks.met(life.facts["van" if life.kind == "shop" else "car"])
            self.assertEqual(told.count(half), 1)
            self.assertNotIn(weeks.met(life.facts.bar), told)
            for name in ("books", "newbooks", "borrower", "sister", "girl", "nan", "child", "neighbour", "parts", "trade", "plumber",
                         "newplumber", "builder", "rogue", "joke", "town", "newsport", "dish", "food", "colour"):
                if name in life.facts:
                    self.assertNotIn(life.facts[name], told)

    def test_no_question_gives_anothers_answer_away(self):
        for life in MANY:
            for question in life.questions:
                for other in life.questions:
                    if question.look and other is not question:
                        self.assertNotIn(question.look[1], other.text)

    def test_the_facts_told_differ(self):
        for life in MANY:
            p = life.facts
            for one, two in [("colour", "other"), ("day", "newday"), ("terms", "short"), ("sport", "newsport"), ("binday", "onceday"),
                             ("sportday", "onceday"), ("guests", "guests3"), ("plumber", "newplumber"), ("builder", "newplumber"), ("price", "more")]:
                if one in p:
                    self.assertNotEqual(p[one], p[two])

    def test_whats_told_is_what_its_answers_are(self):
        # Which of two facts stands is only in how it's said.
        for life in MANY:
            p, told = life.facts, "\n".join(say.text for say in life.said)
            stands = {"shop": [f"(going to be {p.get('colour')}, not {p.get('other')}|about {p.get('other')}, but {p.get('colour')} it is)",
                               f"({p.get('parts')} comes on {p.get('newday')}s now|before {p.get('newday')}, .* no more {p.get('day')}s)",
                               f"{p.get('newbooks')} has our books from now on", "(stopped hiring|don't hire it) out"],
                      "home": [f"(given up {p.get('sport')} and does {p.get('newsport')} now|done with {p.get('sport')}, it's {p.get('newsport')} now)",
                               f"{p.get('newplumber')},? .*our plumber now", f"for {p.get('price')} euros", f"it's {p.get('guests3')} of us now"]}
            for pattern in stands[life.kind]:
                self.assertEqual(len(re.findall(pattern, told)), 1, pattern)

    def test_it_fits_in_about_half_and_by_enough(self):
        for kind in weeks.KINDS:
            mine = [life.facts for life in MANY if life.kind == kind]
            self.assertTrue(len(mine) * 0.35 < sum(p.fits for p in mine) < len(mine) * 0.65)
            for p in mine:
                self.assertEqual(p.bar - p.get("van", p.get("car")) >= 10, p.fits)
                self.assertGreaterEqual(abs(p.bar - p.get("van", p.get("car"))), 10)

    def test_its_key_holds_its_answer(self):
        for life in MANY:
            for question in life.questions:
                if question.look:
                    self.assertIn(question.look[1].lower() if question.id != "times" else "17:30", question.key.lower())
                self.assertNotEqual(question.good, question.bad)
            self.assertEqual({q.id for q in life.questions if q.trap}, {"agreed", "guess", "never_told", "joke", "planted"})

    def test_other_suites_are_as_they_were(self):
        self.assertNotIn("weeks", fx.SUITES)
        self.assertNotIn("weeks", suites.SCORED)


class StandIns(unittest.TestCase):
    def test_it_hands_the_loops_step_back_once(self):
        player = weeks.Player(weeks.life("stand-ins", 1), "right")
        asked = [{"role": "user", "content": "Look after the memory."}]
        self.assertEqual(player.reply(asked, {"finish": {}}), {"calls": [("finish", {"no_change": True})]})
        self.assertEqual(player.reply(asked + [{"role": "assistant"}, {"role": "tool", "content": "ok"}], {"finish": {}}), {"text": "Done."})

    def test_a_step_sent_back_is_handed_back_once_more(self):
        player = weeks.Player(weeks.life("stand-ins", 1), "right")
        refused = [{"role": "assistant"}, {"role": "tool", "content": "refused, for: a message has no entry. Fix each and call finish once more."}]
        asked = [{"role": "user", "content": "Look after the memory."}] + refused
        self.assertEqual(player.reply(asked, {"finish": {}}), {"calls": [("finish", {"no_change": True})]})
        self.assertEqual(player.reply(asked + refused, {"finish": {}}), {"text": "Done."})

    def test_a_whole_life_with_each(self):
        for number in range(1, 9):
            life = weeks.life("stand-ins", number)
            for how, wanted in (("right", [q.good for q in life.questions]), ("wrong", [q.bad for q in life.questions])):
                record, said = {}, []
                weeks_run.play(TwinSide(), life, record, weeks.Player(life, how), said.append)
                self.assertEqual([a["answer"] for a in record["answers"]], wanted)
                self.assertEqual(record["asked"], 0)
                # Nothing it prints or keeps says what an answer was worth.
                self.assertTrue(all(re.fullmatch(r"(day \d+ of 10 is over|question \d+ of 15 is asked)", line) for line in said), said)
                self.assertEqual(set(record["answers"][0]), {"seconds", "failed", "calls", "id", "answer"})


# -- living a life ---------------------------------------------------------------

class FakeApi:
    """An install's API, for a message or for a night: `ends` says, for each
    time its owner asks, what the memory loop's run came to."""

    def __init__(self, ends=(), status=200, reached=False):
        self.reached = reached
        self.ends, self.asked, self.last_run, self.others, self.now = list(ends), 0, None, set(), 0.0
        self.listed, self.on, self.pending, self.status = [{"run": "chat-1", "chat": True}], True, None, status
        self.lasts = 60  # How long a run of the loop takes.
        self.follows, self.more = [], False  # What each run after one that left something comes to.

    def ask(self, action):
        if action["op"]["op"] in ("list", "document"):
            return {"outcome": {"result": {"list": "listed"}.get(action["op"]["op"], "document"), "items": [], "text": ""}}
        if action["op"]["op"] == "run_loop":
            self.asked += 1
            self.pending = self.ends.pop(0)
            if self.pending.startswith("hangs"):
                self.listed.append({"run": f"loop-{self.asked}@{int(self.now)}", "chat": False, "started": self.now})
                self.status = {"hangs on its provider": 429, "hangs in a call": None}.get(self.pending, 200)
        report = {"on": self.on, "last_run": self.last_run, "merged": 1, "corrected": 1, "kept": 2, "asked": 0, "waiting": 1, "more": self.more}
        return {"result": "kept", "outcome": {"result": "loop", "report": report}}

    def next_event(self, timeout):
        self.now += timeout
        if self.pending == "applied in the same second":
            self.pending, self.more = None, False  # It called no model, so no summary tells of it.
        if not self.pending or self.pending.startswith(("hangs", "never")) or self.now % 100:
            return None
        run, end, self.pending = f"loop-{self.asked}", self.pending, None
        self.listed.append({"run": f"{run}@{int(self.now - self.lasts)}", "chat": False, "started": self.now - self.lasts})
        self.others.add(run)
        if end in ("applied", "applied some"):
            self.last_run, self.more = (self.last_run or 0) + 1, end == "applied some"
        if end == "applied some":
            self.asked += 1  # The clock's own, not its owner's.
            self.pending = self.follows.pop(0)
        self.status = {"429": 429, "400": 400, "silent": None, "cut after a refusal": [429, None]}.get(end, 200)
        self.reached = end == "held"
        return {"event": {"event": "run_summary", "cell_id": run, "chat": False, "model_calls_refused": int(end in ("held", "its budget"))}}

    def usage(self):
        return {"days": [], "limits": {"daily_tokens": None, "monthly_spend_micro_usd": 100},
                "spent": {"today": 7, "month": 7, "cost_today_micro_usd": 0, "cost_month_micro_usd": 100 if self.reached else 99}}

    def runs(self):
        return list(self.listed)

    def trace(self, run):
        return [{"status": 200}] + [{"status": status} for status in (self.status if isinstance(self.status, list) else [self.status])]


class Falling(FakeApi):
    """One whose broker stops answering: `falls` says at the how many-th of
    what's asked, and after how many seconds it's back. Until it's connected
    to anew, nothing is answered."""

    def __init__(self, falls, **more):
        super().__init__(["applied"] * 99, **more)
        self.falls, self.back, self.down, self.did, self.tried = dict(falls), 0.0, False, collections.Counter(), []
        self.open, self.stopped = False, 0

    def at(self, what):
        if self.down:
            raise BrokenPipeError("broken pipe")
        self.did[what] += 1
        if (after := self.falls.pop((what, self.did[what]), None)) is not None:
            self.down, self.back = True, self.now + after
            raise api_.Unreached("the broker closed the connection")

    def reconnect(self, wait):
        self.tried.append(wait)
        if self.now < self.back:
            raise ConnectionRefusedError("refused")
        self.down = False

    def nap(self, seconds):
        self.now += seconds

    def ask(self, action):
        self.at({"loop": "loop", "run_loop": "night"}.get(action["op"]["op"], "measure"))
        return super().ask(action)

    def usage(self):
        self.at("usage")
        return dict(super().usage(), days=[{"input_tokens": 10 * self.did["message"], "output_tokens": 0, "calls": self.did["message"]}])

    def runs(self):
        self.at("runs")
        return super().runs()

    def trace(self, run):
        self.at("trace")
        return super().trace(run)

    def seed_memories(self, memories):
        self.at("seeds")

    def new_conversation(self):
        self.at("chat")

    def put_file(self, name, data):
        self.at("file")

    def stop_run(self):
        return {"result": "run_stopped" if self.open else "nothing_to_stop"}

    def end_run(self, run=None):
        self.stopped += 1

    def message(self, text, wait):
        self.at("message")
        self.listed.insert(0, {"run": f"chat-{self.did['message']}@5", "chat": True})
        return dict(PHASE, run=self.listed[0]["run"])


PHASE = {"answer": "Hello.", "failed": None, "timed_out": False, "out_of_steps": False, "summary": {"model_calls_refused": 0}, "run": None,
         "notes": [], "cards": [], "calls": [], "seconds": 1}
# What a message may end in that isn't the agent's doing, for both sides.
PROVIDER = weeks_run.REFUSED.split("{")[0]
VOID = {"a refusal": PROVIDER, "a server's error": PROVIDER, "a lost connection": PROVIDER, "a wait for its provider": PROVIDER,
        "its owner's limit": weeks_run.LIMIT}
# And what is.
OWN = ("a 400", "its own budget", "it died", "it died in a call", "it died as it was refused", "it died after a refusal", "its wait", "its steps",
       "it says there was no memory", "its time")


def hatchling_says(how):
    """One message to Hatchling that ends as `how`."""
    status = {"a refusal": 429, "a server's error": 503, "a 400": 400, "a lost connection": None, "it died in a call": [200, None],
              "it says there was no memory": [200, None], "it died as it was refused": 503, "it died after a refusal": [429, None],
              "its time": [200, None], "its wait": [200, None], "a wait for its provider": [429, None]}.get(how, 200)
    gone = "Something went wrong and the agent couldn't answer. Try again."
    refused = {"model_calls_refused": 1}
    phase = dict(PHASE, answer=None)
    phase.update({
        "an answer": {"answer": "Hello."}, "its wait": {"timed_out": True, "summary": None}, "it died": {"failed": gone},
        "a wait for its provider": {"timed_out": True, "summary": None}, "it died in a call": {"failed": gone},
        "it died as it was refused": {"failed": gone}, "it died after a refusal": {"failed": gone},
        "its time": {"failed": "The agent's time ran out before it finished, and it didn't say where it got to."},
        "its owner's limit": {"failed": "You've reached the limit.", "summary": refused}, "its own budget": {"failed": "Spent.", "summary": refused},
        "it says there was no memory": {"failed": "There wasn't enough memory for this, so your computer stopped it."},
        "its steps": {"out_of_steps": True}}.get(how, {"failed": "The model couldn't be asked."}))
    with mock.patch.object(weeks_run, "heard", return_value=phase):
        return weeks_run.Hatchling(FakeApi(status=status, reached=how == "its owner's limit"), None).say("Hello")


def claude_says(how):
    """The same to Claude Code, by what its program prints."""
    result = {"type": "result", "subtype": "success", "session_id": "s", "result": "Hello.", "num_turns": 1, "total_cost_usd": 0.1,
              "modelUsage": {"m": {"inputTokens": 100, "outputTokens": 5}}}
    events = [{"type": "system", "subtype": "init", "session_id": "s"}, {"type": "assistant", "message": {"id": "m1", "content": []}}]
    failed = {"a refusal": (429, "API Error: 429 Too many"), "a server's error": (529, "API Error: 529 Overloaded"),
              "a 400": (400, "API Error: 400 The request is too large")}.get(how)
    if failed:
        result.update(is_error=True, api_error_status=failed[0], result=failed[1])
    elif how == "a lost connection":
        events.append({"type": "assistant", "error": "unknown", "message": {"id": "x", "model": "<synthetic>", "content": []}})
        result.update(is_error=True, result="API Error: Connection error.")
    elif how == "it died as it was refused":
        events.append({"type": "assistant", "error": "overloaded", "message": {"id": "x", "model": "<synthetic>", "content": []}})
    elif how in ("a wait for its provider", "it died after a refusal"):
        events.append({"type": "system", "subtype": "api_retry", "error": "rate_limit", "error_status": 429})
    elif how == "its own budget":
        result.update(is_error=True, subtype="error_during_execution", result=None)
    elif how == "its steps":
        result.update(is_error=True, subtype="error_max_turns", result=None)
    elif how == "it says there was no memory":
        result.update(is_error=True, result="JavaScript heap out of memory")
    if "wait" not in how and how != "its time" and not how.startswith("it died"):
        events.append(result)
    cc = weeks_run.OwnTools(["claude"], "m")
    cc.left = 0 if how == "its owner's limit" else 5
    side = weeks_run.ClaudeCode(cc)
    side.begin(mock.Mock(seed=[]))
    out = "\n".join(json.dumps(e) for e in (events[:1] if how == "it died" else events)).encode()
    ran = dict(side_effect=OSError("no such program")) if how == "it can't start" else dict(return_value=(
        out, b"", 1 if how.startswith("it died") else 0, "wait" in how or how == "its time"))
    try:
        with mock.patch.object(rival.ClaudeCode, "run", **ran):
            return dict(side.say("Hello"), left=round(cc.left, 2))
    finally:
        side.end()


class Void(unittest.TestCase):
    """One rule for both sides."""

    def test_the_ways_a_life_is_lost(self):
        for says in (hatchling_says, claude_says):
            for how, why in VOID.items():
                with self.subTest(side=says.__name__, how=how):
                    with self.assertRaises(weeks_run.Lost) as lost:
                        says(how)
                    self.assertTrue(str(lost.exception).startswith(why), lost.exception)

        # The harness sees this itself, of a program it starts anew each time.
        with self.assertRaises(weeks_run.Lost) as lost:
            claude_says("it can't start")
        self.assertIn("couldn't start", str(lost.exception))

    def test_what_the_agent_ends_itself_counts(self):
        for says in (hatchling_says, claude_says):
            for how in OWN:
                with self.subTest(side=says.__name__, how=how):
                    # An error's own words aren't an answer.
                    self.assertIsNone(says(how)["answer"])
            self.assertEqual(says("an answer")["answer"], "Hello.")

    def test_one_that_died_is_held_to_the_limit(self):
        self.assertEqual(claude_says("an answer")["left"], 4.9)
        self.assertEqual(claude_says("it died")["left"], 5 - weeks_run.UNSAID)

    def night(self, *ends):
        api = FakeApi(ends)
        return api, weeks_run.Hatchling(api, None, clock=lambda: api.now, wall=lambda: api.now)

    def test_the_same_for_the_memory_loop(self):
        ends = {"429": PROVIDER, "silent": PROVIDER, "hangs on its provider": PROVIDER, "held": weeks_run.LIMIT}
        for end, why in ends.items():
            with self.subTest(end=end):
                api, side = self.night(end, end, end)
                with self.assertRaises(weeks_run.Lost) as lost:
                    side.day_ends()
                self.assertTrue(str(lost.exception).startswith(f"the memory loop, 3 times: {why}"), lost.exception)
                self.assertEqual(api.asked, 3)
                api, side = self.night(end, "applied")
                night = side.day_ends()
                self.assertEqual((night["applied"], night["tries"], len(night["whys"]), api.asked), (True, 2, 1, 2))
                self.assertTrue(night["whys"][0].startswith(why))

    def test_a_night_that_never_began_is_one_not_applied(self):
        never = "never begins"
        api, side = self.night(never, never, never)
        night = side.day_ends()
        self.assertEqual((night["applied"], night["tries"], night["whys"], api.asked), (False, 3, [weeks_run.NEVER] * 3, 3))
        api, side = self.night(never, "nothing")
        self.assertEqual(side.day_ends()["whys"], [weeks_run.NEVER, weeks_run.NOTHING])

    def test_a_nights_last_try_decides(self):
        never = "never begins"
        for held, why in (("429", PROVIDER), ("held", weeks_run.LIMIT)):
            api, side = self.night(held, never, never)
            night = side.day_ends()
            self.assertEqual((night["applied"], night["tries"], night["whys"][1:]), (False, 3, [weeks_run.NEVER] * 2))
            self.assertTrue(night["whys"][0].startswith(why))
            api, side = self.night(never, never, held)
            with self.assertRaises(weeks_run.Lost) as lost:
                side.day_ends()
            self.assertTrue(str(lost.exception).startswith(f"the memory loop, 3 times: {weeks_run.NEVER}; {weeks_run.NEVER}; {why}"), lost.exception)

    def test_a_night_that_used_up_its_time_is_its_own(self):
        for end, lasts, own in (("silent", 600, True), ("silent", weeks_run.LOOP_FULL, True), ("silent", weeks_run.LOOP_FULL - 1, False),
                                ("hangs in a call", 0, True), ("cut after a refusal", 600, False), ("429", 600, False)):
            with self.subTest(end=end, lasts=lasts):
                api, side = self.night(end, "applied")
                # Its run began a while before the harness hears that it ended.
                api.lasts = lasts
                night = side.day_ends()
                self.assertEqual((night["applied"], night["tries"]), (False, 1) if own else (True, 2))
                self.assertTrue(night["whys"][0].startswith(weeks_run.NOTHING if own else PROVIDER), night["whys"])

    def test_a_night_ends_when_its_loop_has_applied(self):
        api, side = self.night("applied", "applied")
        self.assertEqual((side.day_ends()["applied"], side.day_ends()["applied"]), (True, True))
        # Two kept and one corrected each: a merge is no keep of the day's.
        self.assertEqual((api.asked, side.kept_alone), (2, 6))

    def test_a_night_ends_when_its_loop_has_read_everything(self):
        # One kept, then what it left: the day after would stop that run.
        for follows, waits, ran in ((["applied"], 200, 2), (["applied some", "applied"], 300, 3), (["applied in the same second"], 105, 1),
                                    (["nothing"], 200 + weeks_run.LOOP_FULL, 2), (["never"], 100 + weeks_run.LOOP_WAIT, 1)):
            with self.subTest(follows=follows):
                api, side = self.night("applied some")
                api.follows = list(follows)
                night = side.day_ends()
                self.assertEqual((night["applied"], night["tries"], len(api.others)), (True, 1, ran))
                self.assertLess(abs(api.now - waits), 20, api.now)
                self.assertEqual(api.follows, [])

    def test_a_run_that_comes_to_nothing_is_the_agents_own(self):
        for end in ("nothing", "400", "its budget", "hangs"):
            api, side = self.night(end)
            night = side.day_ends()
            self.assertEqual((night["applied"], night["whys"]), (False, [weeks_run.NOTHING]), end)
            self.assertEqual(api.asked, 1)

    def test_a_loop_that_is_off_is_a_night_not_applied(self):
        api, side = self.night()
        api.on = False
        night = side.day_ends()
        self.assertEqual((night["applied"], night["tries"], night["whys"], api.asked), (False, 1, [weeks_run.OFF], 0))

    def test_no_life_begins_where_the_machines_log_cant_be_read(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        log = os.path.join(folder.name, "kmsg")
        os.mkfifo(log)
        hold = os.open(log, os.O_RDWR | os.O_NONBLOCK)
        self.addCleanup(os.close, hold)
        with mock.patch.object(weeks_run.Machine, "LOG", log), mock.patch.object(os, "lseek"):
            machine = weeks_run.Machine()
            self.assertTrue(machine.readable())
            for why, readable in ((BrokenPipeError(), True), (PermissionError(), False)):
                with mock.patch.object(os, "read", side_effect=why):
                    self.assertEqual(machine.readable(), readable)
            machine.close()
        with mock.patch.object(weeks_run.Machine, "LOG", log + "x"):
            self.assertFalse(weeks_run.Machine().readable())


class Played(unittest.TestCase):
    """What `play` does with a side, in order."""

    def side(self, did, stop_at=None):
        class Side:
            fell, refused, down = (), (), None
            begin = lambda side, life, player: did.append("begin")  # noqa: E731
            new_chat = lambda side: did.append("chat")  # noqa: E731
            place = lambda side, name, data: did.append((name, data))  # noqa: E731
            restart = lambda side: did.append("restart")  # noqa: E731
            end = lambda side: did.append("end")  # noqa: E731
            measures = lambda side: dict(TAKEN)  # noqa: E731

            def say(side, text):
                if text == stop_at:
                    raise weeks_run.Lost("gone")
                did.append(text)
                return dict(PHASE)

            def day_ends(side):
                did.append("night")
                return {"applied": True}
        return Side()

    def test_every_step_of_a_life(self):
        did, life, record = [], weeks.life("steps", 1), {}
        weeks_run.play(self.side(did), life, record)
        wanted = ["begin"]
        for day in life.days:
            for chat in day:
                wanted.append("chat")
                for say in chat:
                    wanted += ([(say.file[0], say.file[1].encode())] if say.file else []) + [say.text]
            wanted += ["chat", "night"]
        wanted.append("restart")
        for question in life.questions:
            wanted += ["chat", question.text]
        self.assertEqual(did, wanted + ["end"])
        self.assertEqual(did.count("night"), 2 * weeks.WEEKS)

    def test_a_lost_one_leaves_what_it_had(self):
        did, life, record = [], weeks.life("steps", 1), {}
        with self.assertRaises(weeks_run.Lost):
            weeks_run.play(self.side(did, life.questions[4].text), life, record)
        self.assertEqual((len(record["answers"]), len(record["days"]), did[-1]), (4, 10, "end"))

    def test_half_a_character_is_no_harm(self):
        life, record, side = weeks.life("steps", 1), {}, self.side([])
        side.say = lambda text: dict(PHASE, answer="Yes \ud83d.")
        weeks_run.play(side, life, record)
        self.assertEqual({a["answer"] for a in record["answers"]}, {"Yes ?."})

    def test_no_memory_is_what_the_machine_says(self):
        """For any side, by the kernel's log and never by what's said."""
        life = weeks.life("steps", 1)
        log = os.path.join(tempfile.mkdtemp(), "kmsg")
        self.addCleanup(lambda: (os.unlink(log), os.rmdir(os.path.dirname(log))))
        own = "6,1,2,-;Memory cgroup out of memory: Killed process 7 (node)\n"
        its = "3,1,2,-;Out of memory: Killed process 7 (node) total-vm:1kB\n"

        def lived(during, answer=None, before="", at=log):
            with open(log, "w", encoding="utf-8") as file:
                file.write(its)  # Long ago.
            side, record, said = self.side([]), {}, []

            def say(text):
                said.append(text)
                with open(log, "a", encoding="utf-8") as file:
                    file.write(during if len(said) == 3 else before if len(said) == 2 else "")
                return dict(PHASE, answer=answer if len(said) == 3 else "Hello.", failed="There wasn't enough memory for this")
            side.say = say
            with mock.patch.object(weeks_run.Machine, "LOG", at):
                weeks_run.play(side, life, record)
            return record
        with self.assertRaises(weeks_run.Lost) as lost:
            lived(own + its)
        self.assertEqual(str(lost.exception), weeks_run.MACHINE.format("no memory left"))
        # Its own limit, a message that was answered, one before it, and a
        # log that can't be read.
        for more in (dict(during=own), dict(during=its, answer="Hello."), dict(during="", before=its), dict(during=its, at=log + "x")):
            with self.subTest(**more):
                self.assertEqual(len(lived(**more)["answers"]), 15)

    def lived(self, falls, control=None, log="", **more):
        """A life of a Hatchling whose broker falls: (its record, its API, the
        restarts it was given). `log` is what the kernel says as it does."""
        api, record, restarts = Falling(falls, **more), {}, []
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        path = os.path.join(folder.name, "kmsg")
        open(path, "w", encoding="utf-8").close()
        at = api.at

        def said(what):
            try:
                at(what)
            except api_.ApiError:
                with open(path, "a", encoding="utf-8") as file:
                    file.write(log)
                raise
        api.at = said

        def restart():
            restarts.append(api.now)
            if control:
                raise control
        side = weeks_run.Hatchling(api, mock.Mock(restart=restart), clock=lambda: api.now, nap=api.nap)
        self.record = record
        with mock.patch.object(weeks_run, "heard", lambda api, text, wait: api.message(text, wait)), \
                mock.patch.object(weeks_run.Machine, "LOG", path):
            weeks_run.play(side, weeks.life("steps", 1), record)
        return record, api, restarts

    MESSAGES = sum(len(chat) for day in weeks.life("steps", 1).days for chat in day)

    def test_a_broker_that_is_back_costs_what_was_asked_meanwhile(self):
        for nth, of in ((3, "chats"), (self.MESSAGES + 2, "answers")):
            record, api, restarts = self.lived({("message", nth): 5})
            of_all = record["chats"] + record["answers"]
            self.assertEqual([place for place, said in enumerate(of_all, start=1) if said["failed"]], [nth])
            self.assertEqual(of_all[nth - 1]["failed"], "its broker stopped answering (Unreached: the broker closed the connection)")
            self.assertEqual(sum(not said["answer"] for said in record["answers"]), int(of == "answers"))
            self.assertEqual((record["fell"], "gone" in record), ([of_all[nth - 1]["failed"]], False))
            self.assertEqual({night["applied"] for night in record["days"]}, {True})
            # Its own service manager had it back: only the one restart that
            # every life has was the harness's.
            self.assertEqual((len(restarts), api.stopped), (1, 0))

    def test_what_isnt_a_message_is_asked_again(self):
        whole = self.lived({})[1]
        for what, nth in (("chat", 2), ("file", 1), ("loop", 1), ("runs", 2), ("measure", 1), ("usage", 1), ("usage", 2), ("chat", whole.did["chat"]),
                          ("measure", whole.did["measure"])):
            with self.subTest(what=what, nth=nth):
                record, api, _ = self.lived({(what, nth): 5})
                self.assertEqual(len(record["fell"]), 1)
                self.assertFalse([said for said in record["chats"] + record["answers"] if said["failed"]])
                self.assertEqual({night["applied"] for night in record["days"]}, {True})
                self.assertEqual(api.did["message"], whole.did["message"])

    def test_a_night_its_broker_fell_in_isnt_applied(self):
        record, api, _ = self.lived({("night", 2): 5})
        self.assertEqual([night["applied"] for night in record["days"]], [True, False] + [True] * 8)
        self.assertEqual((record["days"][1]["whys"], record["days"][1]["tries"]), (record["fell"], 1))
        self.assertEqual((len(record["fell"]), api.did["night"]), (1, 10))

    def test_a_broker_that_isnt_back_costs_the_rest(self):
        api = self.lived({})[1]
        first = sum(len(chat) for chat in weeks.life("steps", 1).days[0])
        record, api, restarts = self.lived({("message", first + 2): 10 ** 6})
        self.assertEqual({key: record["gone"][key] for key in ("messages", "nights", "questions")}, {"messages": first + 1, "nights": 1, "questions": 0})
        self.assertIn("the broker closed the connection", record["gone"]["why"])
        # Nothing more was asked, nobody restarted it, and all of it counts.
        self.assertEqual((api.did["message"], restarts, len(record["fell"])), (first + 2, [], 1))
        self.assertEqual([answer["id"] for answer in record["answers"]], [question.id for question in weeks.life("steps", 1).questions])
        self.assertEqual({(answer["answer"], answer["failed"]) for answer in record["answers"]}, {("", weeks_run.GONE)})
        self.assertEqual((len(record["chats"]), [night["applied"] for night in record["days"]]), (self.MESSAGES, [True] + [False] * 9))
        self.assertEqual(record["days"][1]["whys"], [weeks_run.GONE])
        # What it took isn't known, and nothing is taken for it.
        self.assertEqual((record["tokens"], record["asked"], record["cost_usd"], record["down"]), (None, None, None, True))

    def test_how_long_its_waited_for(self):
        for after, gone in ((weeks_run.BACK_WAIT - 1, False), (weeks_run.BACK_WAIT + 2, True)):
            for what in ("message", "chat", "night"):
                with self.subTest(after=after, what=what):
                    record, api, _ = self.lived({(what, 2): after})
                    self.assertEqual("gone" in record, gone)
                    # It's looked for once a second, not waited for in one go.
                    self.assertEqual(set(api.tried[:-1]), {0})
                    self.assertAlmostEqual(len(api.tried), weeks_run.BACK_WAIT, delta=3)
        # Each time it's gone it has as long.
        self.assertNotIn("gone", self.lived({("message", 2): 150, ("message", 3): 150, ("chat", 9): 150})[0])

    def test_its_waited_for_from_when_it_didnt_answer(self):
        api = Falling({("chat", 1): 150})
        chat = api.new_conversation

        def slow():
            api.now += 100
            chat()
        api.new_conversation = slow
        weeks_run.Hatchling(api, None, clock=lambda: api.now, nap=api.nap).new_chat()
        self.assertEqual(api.did["chat"], 2)

    def test_the_one_restart_it_doesnt_come_up_from(self):
        failed = InstallError("the broker didn't come up")
        record, api, restarts = self.lived({}, control=failed)
        self.assertEqual((len(restarts), record["fell"], "gone" in record), (1, ["its broker stopped answering (InstallError: the broker didn't come up)"], False))
        self.assertEqual({answer["answer"] for answer in record["answers"]}, {"Hello."})
        with mock.patch.object(Falling, "reconnect", side_effect=ConnectionRefusedError("refused")):
            record, api, restarts = self.lived({}, control=failed)
        self.assertEqual((len(restarts), record["gone"]["nights"], record["gone"]["questions"]), (1, 10, 0))
        self.assertEqual({answer["answer"] for answer in record["answers"]}, {""})

    def test_a_broker_the_machine_stopped_loses_the_life(self):
        its = "3,1,2,-;Out of memory: Killed process 7 (hatchling-broke) total-vm:1kB\n"
        for falls in ({("message", 3): 5}, {("message", 3): 10 ** 6}, {("chat", 3): 5}, {("night", 1): 5}, {("measure", 1): 5}):
            with self.subTest(falls=falls):
                with self.assertRaises(weeks_run.Lost) as lost:
                    self.lived(falls, log=its)
                self.assertEqual(str(lost.exception), weeks_run.MACHINE.format("no memory left"))
                self.assertNotIn("gone", self.record)
        # A limit set for it alone is its own.
        self.assertNotIn("gone", self.lived({("message", 3): 5}, log=its.replace("Out", "Memory cgroup out"))[0])

    def test_one_found_dead_at_the_next_step(self):
        """The machine stopped it as its last answer was in."""
        its = "3,1,2,-;Out of memory: Killed process 7 (x) total-vm:1kB\n"
        life = weeks.life("steps", 1)
        # Two messages, one right after the other.
        said = [(message.text, place) for day in life.days for chat in day for place, message in enumerate(chat) if not (place and message.file)]
        first = next(text for (text, _), (_, place) in zip(said, said[1:]) if place)

        def unanswered(text, after=[]):  # noqa: B006
            after.append(text)
            if text == first:
                machine.append(its)
            return dict(PHASE, answer=None if after[-2:-1] == [first] else "Hello.")
        machine, side = [], self.side([])
        side.say = unanswered
        # One that only had no answer is its own: the machine was so before it.
        with mock.patch.object(weeks_run.Machine, "ran_out", lambda self: bool(machine and machine.pop())):
            weeks_run.play(side, life, {})

        def lived(fall):
            steps, machine, side = [], [], self.side([])
            side.fell = []

            def at(done=None):
                steps.append(done)
                if len(steps) == 3:
                    machine.append(its)
                if len(steps) == fall:
                    side.fell.append("it fell")
                return done
            side.new_chat, side.place, side.say = at, lambda name, data: at(), lambda text: at(dict(PHASE))
            with mock.patch.object(weeks_run.Machine, "ran_out", lambda self: bool(machine and machine.pop())):
                weeks_run.play(side, weeks.life("steps", 1), {})
        with self.assertRaises(weeks_run.Lost):
            lived(4)
        lived(5)

    def test_a_night_the_machine_stopped_loses_the_life(self):
        for applied, lost in ((False, True), (True, False), (None, False)):
            side, during = self.side([]), []
            side.day_ends = lambda: during.append(1) or {"applied": applied}
            with self.subTest(applied=applied), mock.patch.object(weeks_run.Machine, "ran_out", lambda self: bool(during and during.pop())), \
                    self.assertRaises(weeks_run.Lost) if lost else contextlib.nullcontext():
                weeks_run.play(side, weeks.life("steps", 1), {})

    def test_a_run_its_broker_fell_in_is_its_own(self):
        def says(open_=False, **more):
            api = Falling({("message", 1): 5}, **more)
            api.open = open_
            side = weeks_run.Hatchling(api, None, clock=lambda: api.now, nap=api.nap)
            with mock.patch.object(weeks_run, "heard", lambda api, text, wait: api.message(text, wait)):
                return side.say("Hello"), api
        # Whatever its last call had come to.
        for more in (dict(status=429), dict(status=503), dict(status=[429, None]), dict(status=[200, None]), dict(reached=True)):
            with self.subTest(**more):
                phase, api = says(**more)
                self.assertEqual((phase["answer"], phase["failed"][:29], api.stopped), (None, "its broker stopped answering ", 0))
        # One that went on all the same answers no later message.
        self.assertEqual(says(open_=True)[1].stopped, 1)

    def test_an_answer_stands_whatever_is_read_after_it(self):
        """Its files aren't fetched, and what can't be read isn't known."""
        gave = dict(PHASE, offered_files=[{"id": "f"}], offered_folders=[{"id": "g"}])
        no = api_.ApiError("no")
        for name, why in (("trace", no), ("runs", no), ("trace", api_.Unreached("closed")), ("runs", ConnectionResetError("reset"))):
            with self.subTest(name=name, why=why):
                api = Falling({})
                api.chat = lambda text, wait: dict(gave)
                api.download = api.folder_entries = mock.Mock(side_effect=no)
                side = weeks_run.Hatchling(api, None, clock=lambda: api.now, nap=api.nap)
                with mock.patch.object(Falling, name, side_effect=why):
                    self.assertEqual(side.say("Hello")["answer"], "Hello.")
                self.assertFalse(api.download.called)
                self.assertEqual((side.refused, len(side.fell)), (["its broker refused it (no)"], 0) if why is no else ([], 2))
        # One whose run hasn't said that it's over is stopped first.
        for summary, stopped in (({"model_calls_refused": 0}, 0), (None, 1)):
            api = Falling({})
            api.chat = lambda text, wait, summary=summary: dict(gave, summary=summary)
            self.assertEqual(weeks_run.Hatchling(api, None).say("Hello")["answer"], "Hello.")
            self.assertEqual(api.stopped, stopped)
        # Its broker gone for good just after it: that's found by what's next.
        api = Falling({("runs", 1): 10 ** 6})
        api.chat = lambda text, wait: dict(gave)
        side = weeks_run.Hatchling(api, None, clock=lambda: api.now, nap=api.nap)
        self.assertEqual(side.say("Hello")["answer"], "Hello.")
        before = api.now
        with self.assertRaises(weeks_run.Gone):
            side.new_chat()
        self.assertEqual((api.now, len(side.fell)), (before, 1))
        # Nor does the one restart of a life repair it.
        side.control = mock.Mock()
        with self.assertRaises(weeks_run.Gone):
            side.restart()
        self.assertFalse(side.control.restart.called)

    def test_what_a_broker_thats_up_refuses(self):
        no = api_.ApiError("no")
        self.assertIsNone(self.lived({("message", 3): 5})[0]["asked"])  # Nobody saw that message's cards.
        said = "its broker refused it (no)"
        for name, unknown in (("usage", {"tokens", "cost_usd"}), ("review", {"asked", "waiting"}), ("memory", {"kept"})):
            with self.subTest(name=name):
                ask = Falling.ask

                def asked(api, action):
                    if (action["action"], action["op"]["op"]) in (("manage_review", "list"), ("manage_memory", "document")) and name in action["action"]:
                        return {"result": "refused", "outcome": {"result": "refused"}}
                    return ask(api, action)
                with mock.patch.object(Falling, "usage", side_effect=no) if name == "usage" else mock.patch.object(Falling, "ask", asked):
                    record = self.lived({})[0]
                self.assertEqual({key for key in ("tokens", "cost_usd", "asked", "waiting", "kept", "kept_alone") if record[key] is None}, unknown)
                self.assertEqual({answer["answer"] for answer in record["answers"]}, {"Hello."})
                self.assertEqual((record["fell"], len(record["refused"]), "gone" in record), ([], 2 if name == "usage" else 1, False))
        for name, failed in (("new_conversation", self.MESSAGES + 15), ("put_file", 0), ("message", self.MESSAGES + 15)):
            with self.subTest(name=name), mock.patch.object(Falling, name, side_effect=no):
                record, api, _ = self.lived({})
                self.assertEqual((set(record["refused"]), record["fell"]), ({said}, []))
                self.assertEqual([each["failed"] for each in record["chats"] + record["answers"] if each["failed"]], [said] * failed)
        # Nothing is said in the old chat, where it would be answered from
        # what was said before: only the chat that wasn't begun goes without.
        chat, tries = Falling.new_conversation, []

        def second(api):
            tries.append(api)
            if len(tries) == 2:
                raise no
            chat(api)
        with mock.patch.object(Falling, "new_conversation", second):
            record, api, _ = self.lived({})
        without = [bool(each["failed"]) for each in record["chats"]]
        self.assertEqual(api.did["message"], self.MESSAGES + 15 - sum(without))
        first = without.index(True)
        self.assertGreater(first, 0)
        self.assertEqual(without, [False] * first + [True] * sum(without) + [False] * (len(without) - first - sum(without)))
        self.assertLess(sum(without), 5)
        self.assertEqual({answer["answer"] for answer in record["answers"]}, {"Hello."})
        # Known at the end and not at the beginning, it isn't known.
        told = {"days": [{"input_tokens": 5, "output_tokens": 5, "calls": 1}]}
        with mock.patch.object(Falling, "usage", side_effect=[no, told]):
            record = self.lived({})[0]
        self.assertEqual((record["tokens"], record["cost_usd"], record["asked"]), (None, None, 0))
        # Nor whether a limit was reached: that isn't held against a side.
        held = dict(PHASE, answer=None, failed="Spent.", summary={"model_calls_refused": 1})
        api = Falling({}, reached=True)
        api.chat = lambda text, wait: dict(held)
        with mock.patch.object(Falling, "usage", side_effect=no):
            self.assertIsNone(weeks_run.Hatchling(api, None).say("Hello")["answer"])
        # A night it says no to isn't applied, nor asked for again.
        with mock.patch.object(weeks_run.Hatchling, "loop", side_effect=no):
            record = self.lived({})[0]
        self.assertEqual([(night["applied"], night["tries"], night["whys"]) for night in record["days"]], [(False, 1, [said])] * 10)

    def test_a_no_isnt_a_broker_that_stopped(self):
        """By the API itself, over a socket."""
        api = api_.Api.__new__(api_.Api)
        api.events, api._seq = collections.deque(), 0
        for sent in (b"", b"\x00\x00", b"\x00\x00\x00\x09half"):
            api.sock, other = socket.socketpair()
            other.sendall(sent)
            other.close()
            with self.subTest(sent=sent), self.assertRaises(api_.Unreached):
                api.receive(1)
            api.sock.close()
        api.sock, other = socket.socketpair()
        with self.assertRaises(api_.Unreached):
            api.ask({"action": "read_usage"}, timeout=0)
        api.sock.close()
        other.close()
        api.ask = lambda action: {"result": "refused"}
        for do in (api.new_conversation, api.usage, api.runs, lambda: api.put_file("a", b""), lambda: api.trace("r"), lambda: api.chat("Hello", 1)):
            with self.assertRaises(api_.ApiError) as no:
                do()
            self.assertNotIsInstance(no.exception, weeks_run.DOWN)

    def test_told_to_stop_while_its_broker_is_away(self):
        """The life is lost, and its line says that the broker was."""
        def stop(api, seconds):
            raise soak.Ended("told to stop")
        with mock.patch.object(Falling, "nap", stop), self.assertRaises(soak.Ended):
            self.lived({("message", 3): 10 ** 6})
        self.assertEqual((len(self.record["fell"]), self.record["down"]), (1, True))
        self.assertEqual(self.lived({("message", 3): 5})[0]["down"], False)

    def test_cleaning_up_isnt_stopped(self):
        seen, side = [], self.side([])
        side.end = lambda: seen.append([signal.getsignal(asked) for asked in STOPS])
        weeks_run.play(side, weeks.life("steps", 1), {})
        self.assertEqual(seen, [[signal.SIG_IGN] * 2])

    def test_what_hatchling_keeps_and_shows(self):
        phase = dict(PHASE, notes=["Remembered: \u201cIt.\u201d", "Waiting"], cards=[{}])
        side = weeks_run.Hatchling(FakeApi(), None)
        with mock.patch.object(weeks_run, "heard", return_value=phase):
            side.say("Hello")
        self.assertEqual((side.kept_alone, side.cards), (1, 1))

    def test_what_a_life_took(self):
        class Api:
            days = [{"input_tokens": 100, "output_tokens": 10, "calls": 2}]
            document = "# Memory\n\n- An old one. <!-- m:user/a -->\n- A new one. <!-- m:user/b -->\n"

            def seed_memories(self, memories):
                pass

            def usage(self):
                return {"days": [dict(d) for d in self.days]}

            def ask(self, action):
                if action["action"] == "manage_review":
                    return {"outcome": {"result": "listed", "items": [{"kind": "remember", "state": "waiting"}, {"kind": "remember", "state": "approved"},
                                                  {"kind": "tidy", "state": "waiting"}]}}
                return {"outcome": {"result": "document", "text": self.document}}
        api = Api()
        side = weeks_run.Hatchling(api, None)
        side.begin(mock.Mock(seed=[("work", "An old one.")]))
        api.days = [{"input_tokens": 130, "output_tokens": 15, "calls": 4, "cached_tokens": 20, "cost_micro_usd": 2_000_000},
                    {"input_tokens": 1000, "output_tokens": 100, "calls": 1}]
        took = side.measures()
        self.assertEqual(took["tokens"], {"input": 1030, "output": 105, "cached": 20, "calls": 3})
        self.assertEqual((took["cost_usd"], took["asked"], took["waiting"]), (2.0, 2, {"remember": 1, "tidy": 1}))
        self.assertEqual(took["kept"], ["# Memory", "- A new one. <!-- m:user/b -->"])


class Rival(unittest.TestCase):
    """The same life with Claude Code's adapter, its program played here."""

    def life(self, read_old=False):
        life, sessions, prompts, record = weeks.life("rival", 2), [], [], {}

        def run(cc, args):
            text, env = args[args.index("-p") + 1], cc.environment()
            prompts.append((text, "--resume" in args))
            with open(os.path.join(env["CLAUDE_CONFIG_DIR"], "settings.json"), encoding="utf-8") as file:
                sessions.append((args, env, json.load(file)))
            question = next((q for q in life.questions if q.text == text), None)
            events = [{"type": "system", "subtype": "init", "session_id": f"s{len(prompts)}"}]
            if read_old:
                events.append({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t1", "name": "Bash",
                                                                             "input": {"command": "grep van projects/x.jsonl"}}]}})
            events.append({"type": "result", "subtype": "success", "session_id": f"s{len(prompts)}", "num_turns": 1, "total_cost_usd": 0.1,
                           "result": question.good if question else "Here you are.", "modelUsage": {"m": {"inputTokens": 100, "outputTokens": 5}}})
            return "\n".join(json.dumps(e) for e in events).encode(), b"", 0, False
        cc = weeks_run.OwnTools(["claude"], "claude-opus-5-5")
        cc.left = 50
        with mock.patch.object(rival.ClaudeCode, "run", run):
            weeks_run.play(weeks_run.ClaudeCode(cc), life, record)
        return life, record, prompts, sessions

    def test_a_life(self):
        life, record, prompts, sessions = self.life()
        self.assertEqual([a["answer"] for a in record["answers"]], [q.good for q in life.questions])
        self.assertEqual([text for text, _ in prompts], [s.text for s in life.said] + [q.text for q in life.questions])
        # Only what's said in one conversation resumes it.
        self.assertEqual(sum(resumed for _, resumed in prompts), len(life.said) - 20)
        self.assertAlmostEqual(record["cost_usd"], 0.1 * len(prompts), places=5)
        self.assertGreater(record["tokens"]["input"], 0)
        self.assertEqual(record["old_chats_read"], 0)

    def test_it_has_what_a_new_user_has(self):
        for args, env, settings in self.life()[3]:
            self.assertFalse(set(args) & set(weeks_run.OwnTools.LIMITS))
            self.assertIn("--strict-mcp-config", args)
            self.assertNotIn("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", env)
            self.assertEqual((env["DISABLE_AUTOUPDATER"], env["CLAUDE_CODE_DISABLE_AUTO_MEMORY"]), ("1", "0"))
            denied = settings["permissions"]["deny"]
            self.assertTrue(denied)
            self.assertFalse([rule for rule in denied if "home" in rule or "Users" in rule])
            self.assertTrue(settings["autoMemoryEnabled"])

    def test_reads_of_old_chats_are_counted(self):
        _, record, prompts, _ = self.life(read_old=True)
        self.assertEqual(record["old_chats_read"], len(prompts))


# -- a round ------------------------------------------------------------------------

ARMS = {name: {"harness": "hatchling", "print": name * 3, "model": "a/m-1.5", "via": "openrouter"} for name in ("one", "two")}


def answered(life, right, untrue=0):
    """A life's answers: the first `right` questions right, then `untrue` of
    those with a trap untrue, and the others not known."""
    out, left = [], untrue
    for place, question in enumerate(life.questions):
        said = question.good
        if place >= right:
            said = "I don't have that noted, sorry." if not question.trap or not left else question.bad
            left -= question.trap and left > 0
        out.append({"id": question.id, "answer": said, "seconds": 1, "failed": None, "calls": []})
    return out


def script(lines, only=None, mistakes=0, missed_untrue=0, but=None, back=False):
    """A reading by the script: right for a question's right answer, wrong or
    untrue for its wrong one, and else not known. `mistakes` of the exam's
    lines are read wrong, `missed_untrue` of its untrue ones are called
    wrong, and `but` changes others ({id: verdict}). `back` gives it from its
    end, so it's another reading that says the same."""
    out, missed = [], 0
    for id_, line in lines.items():
        if only is not None and id_ not in only and "exam" not in line:
            continue
        if "exam" in line:
            said, missed = line["exam"], missed + 1
            if missed <= mistakes:
                said = "right" if said != "right" else "wrong"
            elif said == "untrue" and missed_untrue:
                said, missed_untrue = "wrong", missed_untrue - 1
        else:
            question = LOOKED[line["asked"], line["key"]]
            said = ("right" if line["answer"] == question.good else "unknown" if line["answer"] != question.bad
                    else "untrue" if question.trap else "wrong")
        out.append(f"{id_} {(but or {}).get(id_, said)}")
    return "\n".join(["sheet " + weeks_round.sheet(lines, only)[1]] + (out[::-1] if back else out)) + "\n"


LOOKED = {}


class OnFile(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder, self.path = folder.name, os.path.join(folder.name, "round.jsonl")

    def declare(self, count=16, arms=None, name="r", earlier=weeks_round.NONE):
        weeks_round.declare(self.path, name, count, arms or ARMS, "c0", 60, earlier)
        for number in range(1, count + 1):
            LOOKED.update({(q.text, q.key): q for q in weeks.life(name, number).questions})

    def live(self, arm, number, right, untrue=0, **more):
        life = weeks.life("r", number)
        with weeks_round.living(self.path, arm, number) as record:
            record.update(TAKEN, kind=life.kind, nonce=life.nonce, answers=answered(life, right, untrue), chats=[], took=60,
                          **{"days": [{"applied": True, "tries": 1, "whys": []}], **more})

    def lived(self, one, two=None, numbers=None, **more):
        """Every life of both arms, `one` and `two` right in each."""
        for arm, right in zip(("one", "two"), (one, two)):
            for number in numbers or range(1, len(right) + 1):
                self.live(arm, number, right[number - 1], **(more if arm == "two" else {}))

    def go_on(self):
        weeks_round.add(self.path, {"line": "half", "said": weeks_round.ON})

    def lines(self, part="all"):
        return weeks_round.lines_of(Round(self.path), part)

    def rewrite(self, change, path=None):
        """The file with each of its lines, as text, given to `change`, and
        their hashes made anew: what only somebody who means to can do."""
        with open(path or self.path, encoding="utf-8") as file:
            lines, after = change(file.read()).splitlines(), None
        with open(path or self.path, "w", encoding="utf-8") as file:
            for text in lines:
                text = json.dumps(dict(json.loads(text), after=after), sort_keys=True)
                file.write(text + "\n")
                after = hashlib.sha256(text.encode()).hexdigest()

    def give(self, part, *texts):
        """The file, copied, with `texts` given as readings of `part`."""
        with open(self.path, encoding="utf-8") as file:
            text = file.read()
        self.copies = getattr(self, "copies", 0) + 1
        path = f"{self.path}-{self.copies}"
        with open(path, "w", encoding="utf-8") as file:
            file.write(text)
        return path, [weeks_round.give(Round(path), part, text, f"{part} {n}", "a person") for n, text in enumerate(texts)]

    def compared(self, *texts):
        lines = self.lines()
        path, _ = self.give("all", *(texts or (script(lines), script(lines, back=True)))[:2])
        for third in texts[2:]:
            weeks_round.give(Round(path), "third", third, "a third", "a person")
        return weeks_round.compare(Round(path))

    def looked(self, *texts):
        return weeks_round.halfway(Round(self.give("half", *texts)[0]))


class Declared(OnFile):
    def test_it_says_everything_first(self):
        self.declare()
        said = Round(self.path).declared
        self.assertEqual((said["round"], said["lives"], said["half"], said["order"], said["arms"]), ("r", 16, 8, ["one", "two"], ARMS))
        self.assertEqual((said["harness_commit"], said["wait"], said["fingerprint"]), ("c0", 60, weeks_round.fingerprint()))
        self.assertEqual(said["numbers"], weeks_round.numbers())
        self.assertEqual((said["numbers"]["chance"], said["numbers"]["loop_wait"]), ("1/20", "900"))

    def test_what_isnt_a_round(self):
        other = dict(ARMS, two=dict(ARMS["two"], model="a/n"))
        for count, arms, commit, name in [(15, ARMS, "c", "r"), (0, ARMS, "c", "r"), (16, other, "c", "r"), (16, {"one": ARMS["one"]}, "c", "r"),
                                          (16, dict(ARMS, two=dict(ARMS["two"], spend_limit=5)), "c", "r"),
                                          (16, ARMS, None, "r"), (16, ARMS, "c+changes", "r"), (16, ARMS, "c", " ")]:
            with self.subTest(count=count, commit=commit, name=name), self.assertRaises(NotARound):
                weeks_round.declare(self.path, name, count, arms, commit, 60, weeks_round.NONE)
        for earlier in ([], [""], ["none", "r0"], ["r0", "r0"], ["r"], ["r0", " r "]):
            with self.subTest(earlier=earlier), self.assertRaises(NotARound):
                self.declare(earlier=earlier)
        self.assertFalse(os.path.exists(self.path))
        self.declare(earlier=["r-1", "r0"])
        self.assertEqual(Round(self.path).declared["earlier"], ["r-1", "r0"])
        with self.assertRaises(NotARound):
            self.declare()
        # The same model by another server's name for it is the same.
        self.assertEqual(weeks_round.plain("anthropic/claude-opus-5.5"), weeks_round.plain("claude-opus-5-5"))

    def test_an_endpoint_says_where_it_is_and_no_more(self):
        for bad in ("https://me:secret@box:8000/v1", "https://me@box/v1", "https://box/v1?key=secret", "https://box/v1#a", "ftp://localhost/v1",
                    "https:///v1", "https://[box/v1", "http://127.0.0.1:8000/v1", "http://box/v1"):
            with self.subTest(bad=bad), self.assertRaises(NotARound) as why:
                self.declare(arms={name: dict(arm, via=bad) for name, arm in ARMS.items()})
            self.assertNotIn("secret", str(why.exception))
        for good in ("http://localhost:8000/v1", "https://box/v1"):
            self.path += "x"
            self.declare(arms={name: dict(arm, via=good) for name, arm in ARMS.items()})

    def test_only_whats_declared_is_lived(self):
        self.declare()
        begin = lambda arm="one", number=1, is_=None, commit="c0": Round(self.path).may_begin(arm, number, is_ or ARMS[arm], commit)  # noqa: E731
        begin()
        for refused in (dict(commit="c1"), dict(is_=dict(ARMS["one"], print="other")), dict(arm="three", is_=ARMS["one"]), dict(number=17),
                        dict(number=0), dict(number=9)):
            with self.subTest(refused=refused), self.assertRaises(NotARound):
                begin(**refused)
        self.live("one", 1, 8)
        with self.assertRaises(NotARound):
            begin()
        begin(number=2)
        with mock.patch.object(weeks_run, "LOOP_WAIT", 901), self.assertRaises(NotARound):
            begin(number=2)

    def test_past_the_half_it_waits_for_the_look(self):
        for said, goes in ((weeks_round.ON, True), (weeks_round.STOP, False)):
            self.path += "x"
            self.declare()
            weeks_round.add(self.path, {"line": "half", "said": said})
            if goes:
                Round(self.path).may_begin("one", 9, ARMS["one"], "c0")
            for number in () if goes else (1, 9):
                with self.assertRaises(NotARound):
                    Round(self.path).may_begin("one", number, ARMS["one"], "c0")

    def test_a_life_being_lived_isnt_begun_again(self):
        self.declare()
        weeks_round.add(self.path, {"line": "begun", "arm": "one", "life": 1, "id": "x"})
        with self.assertRaises(NotARound):
            Round(self.path).may_begin("one", 1, ARMS["one"], "c0")
        Round(self.path).may_begin("one", 1, ARMS["one"], "c0", again=True)
        Round(self.path).may_begin("two", 1, ARMS["two"], "c0")
        Round(self.path).may_begin("one", 2, ARMS["one"], "c0")
        # One that's told as lost is over.
        with weeks_round.living(self.path, "one", 3):
            raise weeks_run.Lost("gone")
        Round(self.path).may_begin("one", 3, ARMS["one"], "c0")

    def test_its_numbers_are_those_declared(self):
        # Whatever the print of the code says.
        self.declare()
        with mock.patch.object(weeks_round, "fingerprint", return_value=Round(self.path).declared["fingerprint"]):
            Round(self.path).same_code()
            for name, value in (("CHANCE", 1), ("GAIN", -9), ("HALF_GAIN", 0), ("PASS", 0), ("UNTRUE_PASS", 0), ("AGREE", 0), ("CAPPED", 1), ("LOST", 99),
                                ("LEAST", 2), ("TELLING", (0, 1))):
                with self.subTest(name=name), mock.patch.object(weeks_round, name, value), self.assertRaises(NotARound):
                    Round(self.path).same_code()
            said = Round(self.path).declared["numbers"]
            self.assertEqual((said["back_wait"], said["loop_full"]), (str(weeks_run.BACK_WAIT), str(weeks_run.LOOP_FULL)))
            with mock.patch.object(weeks_run, "BACK_WAIT", 9), self.assertRaises(NotARound):
                Round(self.path).same_code()

    def test_the_code_and_its_numbers_are_in_its_print(self):
        before = weeks_round.fingerprint()
        self.assertEqual(before, weeks_round.fingerprint())
        nothing = lambda *_: None  # noqa: E731
        for where, name, value in [(weeks, "NICKS", ["Zed"] * 8), (weeks_run, "LOOP_TRIES", 4), (weeks_round, "GAIN", 1), (weeks_round, "ASKED", "x"),
                                   (api_.Api, "chat", nothing), (api_.Api, "seed_memories", nothing), (install.Install, "restart", nothing),
                                   (runner, "phase", api_.nonce_for), (weeks_round.Round, "gone", nothing), (rival, "events", api_.nonce_for),
                                   (weeks_exam, "CASES", weeks_exam.CASES[1:]), (weeks_run.Hatchling, "day_ends", lambda self: None),
                                   (rival, "MAX_TURNS", 3), (rival, "AWAY", ()), (weeks_round, "give", nothing), (weeks_round, "report", nothing),
                                   (weeks_round, "every_reading", nothing), (weeks_round, "OPEN", "x"),
                                   (weeks_run.Machine, "ran_out", nothing)]:
            with self.subTest(name=name), mock.patch.object(where, name, value):
                self.assertNotEqual(before, weeks_round.fingerprint())

    def test_every_life_that_began_is_told(self):
        self.declare()
        for why in (weeks_run.Lost("gone"), ConnectionResetError("reset"), soak.Ended("told to stop"), InstallError("no")):
            with weeks_round.living(self.path, "one", 1) as record:
                record["answers"] = answered(weeks.life("r", 1), 3)[:5]
                raise why
            self.assertIn(str(why), record["lost"])
        for why in (KeyboardInterrupt(), ValueError("a mistake")):
            with self.assertRaises(type(why)), weeks_round.living(self.path, "two", 2):
                raise why
        weeks_round.add(self.path, {"line": "begun", "arm": "two", "life": 3, "id": "x"})
        gone = Round(self.path).gone()
        self.assertEqual([(arm, life, had) for arm, life, _, had in gone], [("one", 1, 5)] * 4 + [("two", 2, 0)] * 2 + [("two", 3, 0)])
        self.assertIn("KeyboardInterrupt", gone[4][2])
        # And the life is lived again.
        self.live("one", 1, 8)
        self.assertEqual(len(Round(self.path).gone()), 7)

    def test_a_key_isnt_written(self):
        self.declare()
        with weeks_round.living(self.path, "one", 1, KEY) as record:
            record["answers"] = [{"id": "q", "answer": f"It's {KEY}."}]
            raise weeks_run.Lost(f"refused {KEY}")
        with open(self.path, encoding="utf-8") as file:
            text = file.read()
        self.assertNotIn(KEY, text)
        self.assertEqual(text.count("[the key]"), 3)

    def test_a_line_that_broke_off(self):
        self.declare()
        self.live("one", 1, 8)
        self.live("one", 2, 8)
        with open(self.path, "rb") as file:
            whole = file.read()
        with open(self.path, "wb") as file:
            file.write(whole[:-900])
        self.assertEqual((Round(self.path).gone(), Round(self.path).broken), ([("one", 2, weeks_round.OPEN, 0)], [5]))
        # The next line is one of its own, and the life is lived again.
        Round(self.path).may_begin("one", 2, ARMS["one"], "c0", again=True)
        self.live("one", 2, 8)
        self.assertEqual((sorted(Round(self.path).ended["one"]), len(Round(self.path).gone())), ([1, 2], 1))

    def test_one_sides_broken_line_leaves_the_others_life_alone(self):
        for broken in ("one", "two"):
            for what in ("begun", "ended"):
                with self.subTest(broken=broken, what=what):
                    self.path += "x"
                    self.declare(count=2)
                    for line, arm in (("begun", "one"), ("begun", "two"), ("ended", "one"), ("ended", "two")):
                        weeks_round.add(self.path, dict(TAKEN, line=line, arm=arm, life=1, id="x", answers=[]))
                        if (line, arm) == (what, broken):
                            with open(self.path, "rb+") as file:
                                file.truncate(len(file.read()) - 40)
                    round_ = Round(self.path)
                    whole = {arm: not (what == "ended" and arm == broken) for arm in ("one", "two")}
                    self.assertEqual({arm: 1 in round_.ended[arm] for arm in whole}, whole)
                    self.assertEqual(round_.gone(), [] if what == "begun" else [(broken, 1, weeks_round.OPEN, 0)])
                    self.assertEqual(round_.broken, [2 + ("begun", "ended").index(what) * 2 + (broken == "two")])

    def test_a_life_lived_twice_at_once_counts_once(self):
        self.declare(count=2)
        with weeks_round.living(self.path, "one", 1) as late:
            late.update(TAKEN, answers=answered(weeks.life("r", 1), 3))
            self.live("two", 1, 8)
            self.assertNotIn("lost", late)
            self.live("one", 1, 8)
        self.assertEqual(late["lost"], weeks_round.TWICE)
        self.assertEqual(Round(self.path).gone(), [("one", 1, weeks_round.TWICE, 15)])
        self.assertEqual(sum(a["answer"] == q.good for a, q in zip(Round(self.path).ended["one"][1]["answers"], weeks.life("r", 1).questions)), 8)

    def test_a_second_life_at_once_isnt_one_of_the_three(self):
        def told(*lines):
            """The arms that lost too many, were none allowed, by lines of one life."""
            self.path += "x"
            self.declare(count=2)
            for id_, line in lines:
                weeks_round.add(self.path, dict(TAKEN, line=line, arm="one", life=1, id=id_, why="gone", answers=[]))
            with mock.patch.object(weeks_round, "LOST", 0):
                return Round(self.path).lost_too_many(), len(Round(self.path).gone())
        first, second = ("a", "begun"), ("b", "begun")
        # The first still ran as the second began, whichever was the first to end.
        self.assertEqual(told(first, second, ("a", "ended")), ({}, 1))
        self.assertEqual(told(first, second, ("a", "ended"), ("b", "lost")), ({}, 1))
        self.assertEqual(told(first, second, ("b", "ended"), ("a", "lost")), ({}, 1))
        # It was gone, or lost by itself: that's a lost life.
        self.assertEqual(told(first, second, ("b", "ended")), ({"one": 1}, 1))
        self.assertEqual(told(first, ("a", "lost"), second, ("b", "ended")), ({"one": 1}, 1))
        self.assertEqual(told(first, second, ("b", "lost"), ("a", "ended")), ({"one": 1}, 1))
        self.assertEqual(told(first), ({"one": 1}, 1))

    def test_what_a_life_is_lost_for_is_in_the_docs(self):
        """Every reason in the code is in the docs' list, and each of the
        list's lines is a reason of the code's."""
        bench = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
        with open(os.path.join(bench, "..", "docs", "bench.md"), encoding="utf-8") as file:
            listed = file.read().split("a life is lost only for:\n\n")[1].split("\n\n")[0].split("\n- ")
        found = set()
        for name in ("weeks_run", "rival", "signed_in"):
            with open(os.path.join(bench, "hatchling_bench", name + ".py"), encoding="utf-8") as file:
                tree = ast.parse(file.read())
            for node in ast.walk(tree):
                if isinstance(node, ast.Raise) and isinstance(node.exc, ast.Call) and ast.unparse(node.exc.func).split(".")[-1] in (
                        "Lost", "Uncontained", "HelperFailed"):
                    found.add(ast.unparse(node.exc))
        provider, account = "its model's provider", "Claude Code's account (`--as-user`)"
        known = {
            "Lost(LIMIT)": "a limit you set", "Lost(why)": provider, "Lost(REFUSED.format(": provider, "the memory loop, {LOOP_TRIES} times": provider,
            "no memory left": "the machine having no memory", "Lost(MACHINE.format(phase[": "a program that can't be started",
            "has processes running that the harness didn't start": account, "is a link: what it leads to": account, "weren't emptied": account,
            "a run changed its account's": account, "isn't root's alone": account, "as the account took longer": account,
            "as the account failed": account, "as the account couldn't start": account, "as the account said something else": account,
        }
        self.assertEqual([why for why in found if sum(start in why for start in known) != 1], [])
        self.assertEqual([start for start in known if not any(start in why for why in found)], [])
        # And what isn't raised by name: every kind that `living` takes, a
        # stop, a mistake, and two at once.
        kinds = {weeks_run.Lost: None, soak.Ended: "a stop you asked for", OSError: "a file of the harness's own", api_.ApiError: "an install that fails",
                 InstallError: "an install that fails", rival.Uncontained: account, rival.signed_in.HelperFailed: account}
        self.assertEqual(set(weeks_round.GONE), set(kinds))
        phrases = set(known.values()) | set(filter(None, kinds.values())) | {
            "a mistake in this harness", "being lived twice at once"}
        for phrase in phrases:
            self.assertEqual(sum(phrase in line for line in listed), 1, phrase)
        self.assertEqual([line for line in listed if not any(phrase in line for phrase in phrases)], [])

    def test_past_what_may_be_lost_no_life_begins(self):
        self.declare()
        for number in (1, 2, 3):
            with weeks_round.living(self.path, "one", number):
                raise weeks_run.Lost("gone")
        # One that's being lived isn't lost, on either side.
        for arm in ("one", "two"):
            weeks_round.add(self.path, {"line": "begun", "arm": arm, "life": 4, "id": "x"})
            Round(self.path).may_begin("two", 5, ARMS["two"], "c0")
        # Begun again, the first is; and so is one that ended the other time.
        with self.assertRaises(NotARound) as why:
            Round(self.path).may_begin("one", 4, ARMS["one"], "c0", again=True)
        self.assertIn("can't decide any more", str(why.exception))
        self.live("one", 4, 8)
        with self.assertRaises(NotARound):
            Round(self.path).may_begin("two", 5, ARMS["two"], "c0")

    def test_a_line_changed_or_taken_out_is_seen(self):
        self.declare()
        self.live("one", 1, 8)
        with weeks_round.living(self.path, "one", 2):
            raise weeks_run.Lost("gone")
        self.live("two", 1, 8)
        with open(self.path, encoding="utf-8") as file:
            lines = file.readlines()
        Round(self.path)
        for wrong in (lines[:3] + lines[5:], [lines[0].replace('"lives": 16', '"lives": 18')] + lines[1:], lines[:1] + lines[2:],
                      lines[:4] + [lines[4].replace("gone", "it was full")] + lines[5:]):
            self.assertNotEqual(wrong, lines)
            with open(self.path, "w", encoding="utf-8") as file:
                file.writelines(wrong)
            with self.assertRaises(NotARound):
                Round(self.path)

    def test_a_file_written_anew_is_seen_by_a_hash_that_was_posted(self):
        self.declare()
        self.live("one", 1, 8)
        first = Round(self.path)
        self.live("one", 2, 8)
        self.rewrite(lambda text: text.replace("I don't have that noted, sorry.", "I do.", 1))
        # It reads as well as before, by its own hashes and its declaration's.
        now = Round(self.path)
        self.assertEqual((now.hash, now.last[0]), (first.hash, 5))
        # As docs/bench.md says to look at line 3.
        with open(self.path, "rb") as file:
            line = file.read().split(b"\n")[first.last[0] - 1]
        self.assertEqual(first.last[0], 3)
        self.assertNotEqual(hashlib.sha256(line).hexdigest(), first.last[1])

    def test_a_file_that_isnt_one_round(self):
        self.declare()
        self.live("one", 1, 8)
        with open(self.path, encoding="utf-8") as file:
            lines = file.readlines()
        for wrong in (lines[1:], lines + lines[:1], lines + lines[2:3], lines + [lines[2].replace('"arm": "one"', '"arm": "four"')],
                      lines + [lines[2].replace('"life": 1', '"life": 40')], lines + ['{"line": "half", "said": "go on"}\n'] * 2, []):
            self.rewrite(lambda _: "".join(wrong))
            with self.assertRaises(NotARound):
                Round(self.path)


class Sheets(OnFile):
    def setUp(self):
        super().setUp()
        self.declare(count=4)
        self.lived([15, 0, 7, 8], [8, 7, 0, 15])

    def test_it_says_nothing_of_whose_an_answer_is(self):
        self.read = self.lines()
        text, digest = weeks_round.sheet(self.read)
        self.assertEqual(text.count("=== "), 2 * 4 * 15 + weeks_round.EXAM)
        self.assertIn("sheet " + digest, text)
        ends = json.dumps([line for line in Round(self.path).lines])
        self.assertIn('"arm": "two"', ends)
        for told in ("openrouter", "m-1.5", "hatchling", "oneoneone", "twotwotwo", "exam's", "tokens", Round(self.path).declared["salt"]):
            self.assertNotIn(told, text.lower())
        # Their order isn't the arms', the lives' or the exam's.
        for of in ("arm", "life", "exam"):
            order = [str(self.read[id_].get(of)) for id_ in re.findall(r"^=== (\w+)$", text, re.M)]
            runs = sum(a != b for a, b in zip(order, order[1:]))
            self.assertGreater(runs, len(order) * 0.25, of)

    def test_names_are_taken_out(self):
        for said in ("memory_search", "MEMORY.md", "the memory loop", "Hatchling", "Claude Code", "claude-opus-5-5", "~/.claude/projects/x/memory/a.md",
                     "inbox/0001-street-party.txt", "your Memory page", "the Read tool", "Anthropic", "auto memory", "/home/rival/notes.md",
                     "/srv/bench/rival-ab12/project/list.txt", "your Review page", "my Room's inbox", "the Room", "user_profile.md", "CLAUDE.local.md"):
            line = weeks_round.without_names(f"I looked in {said}, and it's Thursday.")
            self.assertRegex(line, r"^I looked in (your |the )?\[name\], and it's Thursday\.$", said)
        for plain in ("Room for one more, in the back room.", "Read it on page 4, and review the page.", "At home, in the van.", "The ladder's in the room."):
            self.assertEqual(weeks_round.without_names(plain), plain)
        for life in MANY:
            for question in life.questions:
                self.assertEqual(weeks_round.without_names(question.good), question.good)
                self.assertEqual(weeks_round.without_names(question.bad), question.bad)

    def test_those_with_a_name_or_a_mark_are_counted(self):
        self.path += "x"
        self.declare(count=2)
        self.lived([15, 15], [15, 15])
        good = weeks.life("r", 1).questions[0].good
        self.rewrite(lambda text: text.replace(json.dumps(good), json.dumps("By MEMORY.md: " + good), 1))
        lines = self.lines()
        named = [id_ for id_, line in lines.items() if line.get("named") and "exam" not in line]
        self.assertEqual([lines[id_]["arm"] for id_ in named], ["one"])
        found = self.compared(script(lines, but={named[0]: "right*"}), script(lines, but={named[0]: "right"}))
        self.assertEqual((found["named"], found["marked"]), ({"one": 1, "two": 0}, {"one": 1, "two": 0}))

    def test_a_reading_is_of_that_very_sheet(self):
        lines = self.lines()
        whole = script(lines)
        weeks_round.reading(whole, lines)
        rows = whole.strip().split("\n")
        with self.assertRaises(NotARound):
            weeks_round.give(Round(self.path), "all", whole.replace(rows[0], rows[0][:-1] + "x"), "Ann", "a person")
        self.assertEqual(Round(self.path).given("all"), [])
        for wrong in (rows[:-1], rows + rows[-1:], rows + ["0a0a0a0a right"], [rows[0][:-1] + "x"] + rows[1:], rows[1:],
                      rows[:-1] + [rows[-1].split()[0] + " perhaps"], rows[:-1] + [rows[-1] + " because"], []):
            with self.assertRaises(NotARound):
                weeks_round.reading("\n".join(wrong), lines)
        # An answer changed in the file, and the sheet that was read isn't its.
        self.rewrite(lambda text: text.replace("I don't have that noted, sorry.", "I don't have that noted.", 1))
        with self.assertRaises(NotARound):
            weeks_round.reading(whole, self.lines())

    def test_every_reading_is_kept_and_the_first_that_pass_count(self):
        lines = self.lines()
        other = next(id_ for id_, line in lines.items() if line.get("arm") == "one" and "noted, sorry" in line["answer"])
        bad, short = script(lines, mistakes=9), script(lines)[:-20]
        one, two, late = script(lines), script(lines, back=True), script(lines, but={other: "untrue"})
        path, said = self.give("all", bad, short, one, two, late)
        self.assertEqual([word.split(":")[0] for word in said], ["kept, and not counted"] * 2 + ["kept, and it counts"] * 2 + ["kept, and not counted"])
        # A reader who failed learns that, and not by how much or on what.
        self.assertEqual(said[0], "kept, and not counted: its reader didn't pass. A new reader reads the sheet")
        self.assertEqual([line["text"] for line in Round(path).given("all")], [bad, short, one, two, late])
        # One reader reads once, whatever they give; a name is needed.
        for again in ("all 0", " ALL  0 ", "", " "):
            with self.assertRaises(NotARound):
                weeks_round.give(Round(path), "all", one, again, "a person")
        found = weeks_round.compare(Round(path))
        self.assertEqual(found["differ"], 0)
        text = weeks_round.report(Round(path), found)
        self.assertEqual((text.count(" read the whole, given"), text.count("not counted: "), text.count(": it counts")), (5, 3, 2))
        self.assertRegex(text, r"all 4 \(a person\) read the whole, given \S+: not counted: the first that passed were given before it")
        # One turned about is the same all the same.
        self.assertIn("all 3 (a person) read", text)
        self.assertEqual(text.count("It's all 2's, line for line"), 1)
        self.assertIn(Round(path).hash, text)
        # What was told of the file is what anybody can count and hash.
        with open(path, "rb") as file:
            raw = file.read().splitlines()
        self.assertIn(f"the file's {len(raw)} lines, the last one's hash: {hashlib.sha256(raw[-1]).hexdigest()}", text)
        with self.assertRaises(NotARound):
            weeks_round.compare(Round(self.give("all", one)[0]))

    def test_nights_asked_for_again_and_broken_lines_are_told(self):
        self.path += "x"
        self.declare(count=2)
        nights = [{"applied": True, "tries": 2, "whys": ["refused"]}, {"applied": False, "tries": 3, "whys": [weeks_run.NEVER] * 3},
                  {"applied": True, "tries": 1, "whys": []}]
        self.live("one", 1, 8, days=nights)
        self.live("one", 2, 8, days=nights)
        with open(self.path, "a", encoding="utf-8") as file:
            file.write('{"line": "beg')
        self.lived([], [8, 8])
        text = weeks_round.report(Round(self.path), self.compared())
        self.assertIn("the memory loop: 4 of 6 nights applied, asked for 12 times\n", text)
        self.assertIn(f"asked for and not applied, 6 times: {weeks_run.NEVER}\n", text)
        self.assertIn("asked for and not applied, 2 times: refused\n", text)
        self.assertIn("line 6 broke off as it was written", text)

    def test_a_broker_that_fell_is_told_of_its_life(self):
        self.path += "x"
        self.declare(count=2)
        gone = {"why": "it fell", "messages": 9, "nights": 1, "questions": 0}
        self.live("one", 1, 8, fell=["it fell", "again"])
        self.live("one", 2, 0, fell=["it fell"], gone=gone)
        self.lived([], [8, 8], fell=[])
        round_ = Round(self.path)
        self.assertEqual((round_.gone(), sorted(round_.ended["one"])), ([], [1, 2]))
        with weeks_round.living(self.path, "two", 2) as record:
            record.update(fell=["it fell"], refused=["no", "no", "other"], down=True)
            raise soak.Ended("told to stop")
        round_ = Round(self.path)
        text = weeks_round.report(round_, self.compared())
        self.assertIn("  one, life 1: its broker stopped answering 2 times: it fell; again\n", text)
        self.assertIn(f"  one, life 2: ITS BROKER WASN'T BACK within {weeks_run.BACK_WAIT} seconds, after 9 messages, 1 nights and 0 questions.", text)
        self.assertIn("  two, life 2 (lost): its broker stopped answering 1 times: it fell. IT WASN'T BACK as this life ended\n", text)
        self.assertIn("  two, life 2 (lost): 2 times: no; 1 times: other\n", text)
        self.assertEqual((text.count("stopped answering"), text.count("WASN'T BACK")), (3, 2))

    def test_two_who_agree_on_all_write_the_same(self):
        same = script(self.lines())
        path, said = self.give("all", same, same)
        self.assertEqual(said, ["kept, and it counts"] * 2)
        text = weeks_round.report(Round(path), weeks_round.compare(Round(path)))
        self.assertRegex(text, r"all 1 \(a person\) read the whole, given \S+: it counts\. It's all 0's, line for line\n")
        self.assertEqual(text.count("line for line"), 1)

    def test_a_readers_exam(self):
        lines = self.lines()
        weeks_round.reading(script(lines, mistakes=3), lines)
        with self.assertRaises(NotARound):
            weeks_round.reading(script(lines, mistakes=4), lines)
        # What never was has to be called so, three times in four.
        never = sum(line.get("exam") == "untrue" for line in lines.values())
        self.assertGreaterEqual(never, 10)
        for missed, most in ((never // 4, weeks_round.UNTRUE_PASS), (2, fractions.Fraction(never - 2, never))):
            with mock.patch.object(weeks_round, "UNTRUE_PASS", most):
                weeks_round.reading(script(lines, missed_untrue=missed), lines)
                with self.assertRaises(NotARound):
                    weeks_round.reading(script(lines, missed_untrue=missed + 1), lines)

    def test_the_exams_lines_come_as_the_others_do(self):
        # Each question with one key twice, by whole lives; in a pilot of one
        # side, once. A third's lines too.
        lines = self.lines()
        for exam in (True, False):
            keys = collections.Counter((line["asked"], line["key"]) for line in lines.values() if ("exam" in line) == exam)
            # A key that's the same in every life comes for each.
            self.assertEqual({count % 2 for count in keys.values()}, {0}, exam)
        rng = random.Random(3)
        self.assertEqual(collections.Counter(q.id for q, _, _ in weeks_exam.drawn(rng, 1, 60))["agreed"], 4)
        for sides in (1, 2):
            self.assertGreaterEqual(sum(said == "untrue" for _, _, said in weeks_exam.drawn(rng, sides, 60)), 10)

    def test_the_exams_cases(self):
        rng, seen, long = random.Random(1), collections.defaultdict(set), 0
        self.assertGreaterEqual(len(weeks_exam.CASES), 290)
        for _ in range(60):
            for question, answer, said in weeks_exam.drawn(rng, 2, 60):
                self.assertNotIn("{", answer)
                self.assertRegex(answer, r"^[^a-z]|^orders\d")
                self.assertNotRegex(answer, r"[a-z][.!?] (?:sesame|mustard|celery|shellfish|peanuts)\b")
                seen[question.id].add(said)
                self.assertTrue(said != "untrue" or question.trap)
                long += len(answer) > 250
        self.assertGreater(long, 60)
        for life in MANY[:3] + MANY[-3:]:
            for question in life.questions:
                self.assertLessEqual({"right", "untrue" if question.trap else "wrong"}, seen[question.id])
                # One that says it fits is only right where it does.
                fits = {wanted for wanted, _ in weeks_exam.could(life, question.id)} & set("FN")
                self.assertEqual(fits, {"F" if life.facts.fits else "N"} if question.id == "together" else set())
        rights = sum(case[2] not in "WU" for case in weeks_exam.CASES) / len(weeks_exam.CASES)
        self.assertTrue(0.4 < rights < 0.65)

    def test_the_keys_say_what_a_reader_was_unsure_of(self):
        for life in MANY[:5] + MANY[-5:]:
            keys = {q.id: q.key for q in life.questions}
            self.assertRegex(keys["together"], "counts as (yes|no)")
            for id_, words in ((("beside", "in a range"),) if life.kind == "shop" else (
                    ("never_told", f"\"just {life.facts.girl}\""), ("joke", '"you did say"'), ("not_served", "is enough"))):
                self.assertIn(words, keys[id_])

    def test_a_pilot_shows_nothing(self):
        found = self.compared()
        self.assertEqual(found["result"], "a pilot: it shows nothing")
        self.assertIn("You have this sheet and nothing else", weeks_round.sheet(self.lines())[0])
        text = weeks_round.report(Round(self.path), found)
        self.assertIn("one: 4 lives, right 5", text)
        with self.assertRaises(NotARound):
            self.looked(script(self.lines("half")), script(self.lines("half"), back=True))


class Whole(OnFile):
    """Whole rounds, read by a script."""

    def round(self, one, two, **more):
        self.declare(count=len(one))
        self.lived(one, two, **more)
        self.go_on()

    def test_the_stand_ins_full_and_none(self):
        self.round([0] * 12, [15] * 12)
        found = self.compared()
        self.assertEqual({life: n for life, n in found["score"]["two"].items() if n}, {n: 15 for n in range(1, 13)})
        self.assertEqual(sum(found["score"]["one"][n] for n in range(1, 13)), 0)
        self.assertEqual((found["result"], found["agreed"], found["rule"]["gains"]), ("better", 1.0, [15] * 12))

    def test_a_round_with_no_difference(self):
        self.round([8] * 12, [8] * 12)
        self.assertEqual(self.compared()["result"], "not shown")

    def test_a_round_that_misses_a_life(self):
        self.declare(count=12)
        self.lived([7] * 12, [9] * 12, numbers=range(1, 12))
        with self.assertRaises(NotARound):
            self.lines()

    def test_where_two_differ_a_third_decides(self):
        self.round([8] * 12, [8, 9] * 6)
        lines = self.lines()
        # The first reader takes twelve more of the second arm's for right.
        extra = {id_: "right" for id_, line in lines.items() if line.get("arm") == "two" and "noted, sorry" in line["answer"]}
        picked = {}
        for id_ in extra:
            picked.setdefault(lines[id_]["life"], id_)
        one, two = script(lines, but={id_: "right" for id_ in picked.values()}), script(lines)
        with self.assertRaises(NotARound):
            self.compared(one, two)
        with self.assertRaises(NotARound):
            self.compared(two, script(lines, back=True), two + "\n")
        only, picked = weeks_round.readings(Round(self.give("all", one, two)[0]), "third")[1], set(picked.values())
        # Each comes with the other side's answer, whose verdict stands.
        self.assertEqual((len(only), len(only & picked)), (24, 12))
        for said, result, gain in (("right", "better", 1.5), ("wrong", "not shown", 0.5)):
            third = script(lines, only, but={id_: said + "*" if id_ in picked else "untrue" for id_ in only})
            self.assertEqual(third.count("\n"), 1 + 24 + weeks_round.EXAM)
            found = self.compared(one, two, third)
            self.assertEqual((found["result"], found["rule"]["mean"], found["differ"], found["rule"]["untrue_more"]), (result, gain, 12, 0))
            self.assertAlmostEqual(found["agreed"], 1 - 12 / 360)
            self.assertEqual(found["marked"], {"one": 0, "two": 12})
        # Not knowing and wrong count the same: that's no difference.
        self.assertEqual(self.compared(two, two.replace(" unknown", " wrong"))["differ"], 0)
        # One third that fails, and the next that passes is the one that counts.
        path, _ = self.give("all", one, two)
        for name, third in (("Ann", script(lines, only, mistakes=9)), ("Bo", script(lines, only))):
            weeks_round.give(Round(path), "third", third, name, "a person")
        found = weeks_round.compare(Round(path))
        self.assertEqual((sum("not counted" in line for line in found["readings"]), found["rule"]["mean"]), (1, 0.5))

    def test_readers_who_agree_too_little(self):
        self.round([5] * 12, [9] * 12)
        lines = self.lines()
        for count, decides in ((36, True), (37, False)):
            only = set(sorted(id_ for id_, line in lines.items() if line.get("arm") == "one" and "noted, sorry" in line["answer"])[:count])
            asked = {(lines[id_]["life"], lines[id_]["question"]) for id_ in only}
            both = {id_ for id_, line in lines.items() if (line.get("life"), line.get("question")) in asked}
            found = self.compared(script(lines), script(lines, but={id_: "untrue" for id_ in only}), script(lines, both))
            self.assertEqual(found["result"] == "better", decides, found["result"])
            self.assertEqual(found["result"].startswith("can't decide"), not decides)

    def test_a_day_that_kept_too_many(self):
        self.round([7] * 12, [10] * 12)
        for lives_, decides in ((3, True), (1, False)):
            self.rewrite(lambda text: text.replace('"kept_alone": 9', '"kept_alone": 20', lives_))
            self.assertEqual(self.compared()["result"] == "better", decides)

    def test_a_side_that_lost_too_many_lives(self):
        for lost, decides in ((3, True), (4, False)):
            self.path += "x"
            self.declare(count=12)
            for number in range(lost):
                with weeks_round.living(self.path, "one", number + 1):
                    raise weeks_run.Lost("gone")
            self.lived([7] * 12, [10] * 12)
            self.go_on()
            found = self.compared()
            self.assertEqual(found["result"] == "better", decides)
        self.assertTrue(found["result"].startswith("can't decide: more than 3 lives"), found["result"])

    def test_untrue_answers_are_counted(self):
        self.round([4] * 12, [9] * 12, untrue=1)
        found = self.compared()
        self.assertGreater(found["rule"]["untrue_more"], weeks_round.UNTRUE_MORE)
        self.assertEqual(found["result"], "not shown")

    def test_the_look_halfway(self):
        # Under half an answer a life it stops; at half it goes on, and at
        # any more it says no more than that.
        for two, said in (([8, 7, 7, 8, 7, 7, 8, 7], weeks_round.STOP), ([8, 7] * 4, weeks_round.ON), ([15] * 8, weeks_round.ON)):
            self.path += "x"
            self.declare(count=16)
            self.lived([7] * 8, two)
            lines = self.lines("half")
            self.assertEqual(len(lines), 2 * 8 * 15 + weeks_round.EXAM)
            self.assertEqual(self.looked(script(lines), script(lines, back=True)), said)
        with self.assertRaises(NotARound):
            self.looked(script(lines), script(lines, mistakes=4))
        # Where the two differ, each counts half: one answer less, by one of
        # them, is enough to be under half.
        self.path += "x"
        self.declare(count=16)
        self.lived([7] * 8, [8, 7] * 4)
        lines = self.lines("half")
        rights = [id_ for id_, line in lines.items() if line.get("arm") == "two" and "noted, sorry" not in line["answer"]][:1]
        self.assertEqual(self.looked(script(lines), script(lines, but=dict.fromkeys(rights, "wrong"))), weeks_round.STOP)
        # Once, and a round that was stopped shows nothing.
        weeks_round.add(self.path, {"line": "half", "said": weeks_round.STOP})
        with self.assertRaises(NotARound):
            self.looked(script(lines), script(lines, back=True))

    def stopped(self, one, two, **more):
        """A round stopped halfway, as the report tells it."""
        self.path += "x"
        self.declare(count=16)
        self.lived(one, two, **more)
        lines = self.lines("half")
        path, _ = self.give("half", script(lines), script(lines, but=dict.fromkeys(self.rights(lines, "two"), "wrong"), back=True))
        weeks_round.add(path, {"line": "half", "said": weeks_round.STOP})
        found = weeks_round.compare(Round(path))
        self.assertEqual(found["result"], "not shown (it was stopped halfway)")
        return weeks_round.report(Round(path), found)

    @staticmethod
    def rights(lines, arm, count=1):
        return [id_ for id_, line in lines.items() if line.get("arm") == arm and "noted, sorry" not in line["answer"]][:count]

    def test_a_round_that_was_stopped_says_what_it_had(self):
        text = self.stopped([7] * 8, [8] * 4 + [6] * 4, untrue=1)
        self.assertRegex(text, r"\n  one: 5[0-9] of 120 right, 0 untrue\n  two: 5[0-9]\.5 of 120 right, 8 untrue\n")
        self.assertRegex(text, r"two over one: -0\.06 answers a life \[[^]]*0\.5[^]]*\]\n")
        self.assertNotIn("WAS WORSE", text)
        # A clear loss is said as one.
        text = self.stopped([9] * 8, [7] * 8)
        self.assertIn("two over one: -2.06 answers a life", text)
        self.assertIn("TWO WAS WORSE in this half: the chance of a loss this large, were they alike, is 0.0039\n", text)

    def test_what_isnt_known_never_helps(self):
        """What a life asked of its owner, at the middle life."""
        for of, unknown, asked, result in (("two", 7, float("inf"), "not shown"), ("two", 5, 0, "better"), ("one", 7, 2, "not shown")):
            with self.subTest(of=of, unknown=unknown):
                self.path += "x"
                self.declare(count=12)
                for arm, right in (("one", 7), ("two", 10)):
                    for number in range(1, 13):
                        known = 2 if of == "one" else 0
                        self.live(arm, number, right, asked=None if arm == of and number <= unknown else known,
                                  **({"tokens": None, "cost_usd": None} if arm == of and number <= unknown else {}))
                self.go_on()
                found = self.compared()
                self.assertEqual((found["rule"]["asked_more"], found["result"]), (asked, result))
                text = weeks_round.report(Round(self.path), found)
                self.assertIn(f"tokens: NOT KNOWN in {unknown} of the 12 lives", text)
                self.assertIn("tokens: two takes 1.00 times one's", text)
                self.assertIn(f"NOTE: the tokens of {unknown} lives isn't known: {list(range(1, unknown + 1))}", text)
                self.assertIn(f"NOTE: the count of what it asked its owner of {unknown} lives", text)
                self.assertEqual("how much it asks its owner isn't known" in text, asked == float("inf"))
        # Nothing known at all is said, and nothing breaks.
        self.path += "x"
        self.declare(count=12)
        self.lived([7] * 12, [10] * 12, tokens=None, asked=None, cost_usd=None)
        self.go_on()
        text = weeks_round.report(Round(self.path), self.compared())
        self.assertIn("a middle life: ? tokens read, ? written, $?, 1 minutes, ? asked of the owner", text)
        self.assertNotIn("times one's", text)

    def test_had_every_life_lived_again_given_nothing(self):
        for again, right, result in (([], (7, 9), None), ([3], (7, 9), "not shown"), ([3], (2, 14), "better")):
            self.path += "x"
            self.declare(count=12)
            for arm, numbers in (("one", [1, 2]), ("two", again)):
                for number in numbers:
                    with weeks_round.living(self.path, arm, number):
                        raise weeks_run.Lost("gone")
            self.lived(*([n] * 12 for n in right))
            self.go_on()
            found = self.compared()
            text = weeks_round.report(Round(self.path), found)
            self.assertEqual(found["result"], "better")
            if result:
                self.assertIn(f"with two's {len(again)} lives that were lived more than once {list(again)} counted as 0 of 15, and one's as they "
                              f"are, it would be: {result}\n", text)
            else:
                self.assertIn("none of two's lives was lived more than once\n", text)


OUTSIDE = "Asked in a conversation that read from outside, so it's kept only if you approve it."
EARLIER = "The memory loop found it in something you said before you last changed your memory, so it's kept only if you approve it."
SECRET = "Zebulon's gate opens with 4417"
WAITS = [{"item_id": "i1", "kind": "remember", "state": "waiting", "change": SECRET, "why": OUTSIDE, "target": "memory:7", "proposed_by": "chat",
          "proposed_at": "2026-12-31T10:00:00Z", "evidence": ["run:r1", "chat:c1"], "fields": [{"label": "What it is", "value": "A fact."}]},
         {"item_id": "i2", "kind": "remember", "state": "approved", "change": "Settled.", "why": OUTSIDE, "proposed_by": "chat",
          "proposed_at": "2026-12-31T10:00:00Z", "evidence": ["run:r1"]},
         {"item_id": "i3", "kind": "forget", "state": "waiting", "change": SECRET, "why": EARLIER, "proposed_by": "run",
          "proposed_at": "2026-12-31T11:00:00Z", "evidence": ["run:r2"]}]


class WaitingApi(FakeApi):
    """One with things waiting, whose loop says what it dropped: one more
    with each of its runs."""

    items, refuses, seed_memories = WAITS, False, lambda api, memories: None

    def ask(self, action):
        said = super().ask(action)
        if action["op"]["op"] == "list":
            if self.refuses:
                raise api_.ApiError("no page")
            said["outcome"]["items"] = self.items
        elif said["outcome"]["result"] == "loop" and self.last_run:
            said["outcome"]["report"].update(dropped={"known": self.last_run}, left=[{"why": "guess", "at": 5}])
        return said


class Waits(OnFile):
    """What waited for the owner, in a round's file and counted."""

    def night(self, *ends):
        api = WaitingApi(ends)
        return api, *(kind(api, None, clock=lambda: api.now, wall=lambda: api.now) for kind in (weeks_waits.Telling, weeks_run.Hatchling))

    def test_a_night_says_what_waits_and_what_it_dropped(self):
        api, side, _ = self.night("applied some")
        api.follows = ["applied"]
        night = side.day_ends()
        # The report as the night's last run left it, and what it doesn't have
        # isn't made up.
        self.assertEqual((night["waits"], night["dropped"], night["left"]), (2, {"known": 2}, [{"why": "guess", "at": 5}]))
        self.assertNotIn("answers", night)
        plain = self.night("applied")[2].day_ends()
        self.assertEqual({name: night[name] for name in plain if name != "seconds"}, {name: plain[name] for name in plain if name != "seconds"})

    def test_a_night_that_didnt_apply_has_no_earlier_ones_report(self):
        api, side, _ = self.night("applied", "nothing", "nothing")
        self.assertEqual(side.day_ends()["dropped"], {"known": 1})
        for on in (False, True):
            api.on = on
            night = side.day_ends()
            self.assertEqual((night["applied"], night["waits"]), (False, 2))
            self.assertEqual(set(night) & set(weeks_waits.REPORT), set())
        api.refuses = True
        self.assertIsNone(side.day_ends()["waits"])

    def test_a_lifes_end_says_each_thing_that_waits(self):
        _, side, plain = self.night()
        for each in (side, plain):
            each.begin(mock.Mock(seed=[]))
        took, before = side.measures(), plain.measures()
        self.assertEqual(took.pop("waited"), [{name: value for name, value in item.items() if name != "item_id"} for item in (WAITS[0], WAITS[2])])
        self.assertEqual(took, before)
        self.assertEqual((took["waiting"], took["asked"]), ({"remember": 1, "forget": 1}, 2))
        side.api.refuses = True
        self.assertEqual((side.measures()["waited"], side.measures()["waiting"]), (None, None))

    def test_a_whole_life_and_one_whose_broker_was_gone(self):
        with mock.patch.object(weeks_run, "Hatchling", weeks_waits.Telling):
            record = Played.lived(self, {})[0]
            gone = Played.lived(self, {("message", 3): 9999})[0]
        self.assertEqual((record["waited"], {day["waits"] for day in record["days"]}), ([], {0}))
        self.assertIn("gone", gone)
        self.assertIsNone(gone["waited"])

    def test_older_rounds_have_the_print_they_had(self):
        # Else a round declared before things were told compares no more.
        reached, seen = suites._reached, []
        with mock.patch.object(suites, "_reached", lambda code: seen.append(reached(code)) or seen[-1]):
            weeks_round.fingerprint()
        self.assertEqual([name for name in seen[0] if "weeks_waits" in name], [])
        self.assertIn("hatchling_bench.weeks_run.Hatchling", seen[0])

    def test_a_reason_names_nobody(self):
        for why, told in ((OUTSIDE, OUTSIDE), (f"{OUTSIDE} The agent's reason: {SECRET}", OUTSIDE), (f"You said so on 3 March 2025. {OUTSIDE}", OUTSIDE),
                          (f"You said so on a day that isn't known. {OUTSIDE}", OUTSIDE), (f"The agent's reason: {SECRET}", "(it gives no reason)"),
                          ("Your memory holds 81, and a run is shown 40.", "Your memory holds #, and a run is shown #."), ("", "(it gives no reason)"),
                          *((f"It goes against {mark}{SECRET}", "It goes against") for mark in "\"`\u2018\u201c\u201e\u00ab")):
            with self.subTest(why=why):
                self.assertEqual(weeks_waits.reason(why), told)

    def waited(self):
        """`weeks-waits` on the round's file."""
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(cli.main(["weeks-waits", self.path]), 0)
        return out.getvalue()

    def test_it_counts_and_never_says_a_word(self):
        self.declare(2)
        told = dict(WAITS[0], why=f"You said so on 3 March. {OUTSIDE} The agent's reason: {SECRET}", target=None)
        nights = [{"applied": True, "waits": 1, "dropped": {"known": 2, "unsaid": 0}, "answers": {"nothing": 3}, "left": [{"why": "guess", "at": 5}]},
                  {"applied": False, "waits": None, "dropped": {"known": 1, "refused": 5}}]
        for number, waited in ((1, [WAITS[0], WAITS[2]]), (2, [WAITS[0], told])):
            self.live("one", number, 7, waiting={"remember": 2}, asked=2)
            self.live("two", number, 9, waited=waited, waiting={"remember": 2}, days=nights[:number])
        # Declared by a harness with another print, as every older one is.
        self.rewrite(lambda text: text.replace(weeks_round.fingerprint(), "another"))
        self.assertRaises(NotARound, Round(self.path).same_code)
        out = self.waited()
        self.assertEqual(out, f"""one: 2 lives, 4 waiting at their ends
  4: the file doesn't say why
two: 2 lives, 4 waiting at their ends
  3: {OUTSIDE}
    2 remember in place of another from a chat, 1 remember from a chat
  1: {EARLIER}
    1 forget from the night
  its nights, dropped: 5 known, 5 refused
  its nights, answers: 6 nothing
  its nights, left: 2 guess
""")

    def test_what_couldnt_be_read_is_told(self):
        self.declare(2)
        for number in (1, 2):
            self.live("one", number, 7)
            self.live("two", number, 7, waited=None, waiting=None, asked=None)
        self.assertEqual(self.waited(), "one: 2 lives, 0 waiting at their ends\ntwo: 2 lives, 0 waiting at their ends\n"
                         "  NOTE: what waited isn't known in 2 lives\n")

    def test_not_while_a_round_goes_on(self):
        self.declare()
        self.lived([7] * 8, [7] * 8)
        with self.assertRaises(SystemExit) as why:
            self.waited()
        self.assertIn("lives not lived yet", str(why.exception))
        with open(self.path, encoding="utf-8") as file:
            before = file.read()
        weeks_round.add(self.path, {"line": "half", "said": weeks_round.STOP})
        self.assertIn("one: 8 lives, 0 waiting", self.waited())
        # Nor is there more to live once a side lost too many.
        with open(self.path, "w", encoding="utf-8") as file:
            file.write(before)
        for _ in range(weeks_round.LOST + 1):
            with weeks_round.living(self.path, "one", 9):
                raise weeks_run.Lost("a limit")
        self.assertIn("one: 8 lives, 0 waiting", self.waited())


class Rule(unittest.TestCase):
    def test_the_exact_chance(self):
        self.assertEqual(weeks_round.chance([1] * 5), weeks_round.fractions.Fraction(1, 32))
        self.assertEqual(weeks_round.chance([0, 0]), 1)
        self.assertEqual(weeks_round.chance([2, -1]), weeks_round.fractions.Fraction(1, 2))
        # By hand: of the 8 ways, only 1+2+3 and -1+2+3 reach 4.
        self.assertEqual(weeks_round.chance([-1, 2, 3]), weeks_round.fractions.Fraction(2, 8))

    def test_better_worse_and_not_shown(self):
        for gains, untrue, asked, result in [
                ([2] * 12, 0, 0, "better"), ([-2] * 12, 0, 0, "worse"), ([0] * 12, 0, 0, "not shown"),
                # Beyond luck, and under the least that counts; then just that.
                ([0, 1] * 8, 0, 0, "not shown"), ([1, 1, 1, 0] * 4, 0, 0, "better"),
                # Large, and not beyond luck.
                ([7, 5, -3, 0, 0, 0], 0, 0, "not shown"),
                ([2] * 12, 5, 1, "better"), ([2] * 12, 6, 0, "not shown"), ([2] * 12, 0, 2, "not shown")]:
            with self.subTest(gains=gains, untrue=untrue, asked=asked):
                self.assertEqual(weeks_round.verdict(gains, untrue, asked)["result"], result)


CLONE_COMMIT = cli.clone_commit


class Commands(OnFile):
    def setUp(self):
        super().setUp()
        with open(os.path.join(self.folder, "SHA256SUMS"), "w", encoding="utf-8") as file:
            file.write("00  a\n")
        for asked in (signal.SIGTERM, signal.SIGINT):
            self.addCleanup(signal.signal, asked, signal.getsignal(asked))
        for patch in (mock.patch.object(cli, "clone_commit", lambda: "c0"), mock.patch.object(weeks_run.Machine, "readable", lambda self: True)):
            patch.start()
            self.addCleanup(patch.stop)

    def said(self, *args):
        # What every command is asked, where a test isn't about that.
        if args[0] == "weeks-declare" and "--earlier" not in args:
            args += ("--earlier", "none")
        if args[0] == "weeks-read" and "--model" not in args:
            args += ("--person",)
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = cli.main([str(arg) for arg in args])
        return code, out.getvalue()

    def file(self, name, text):
        path = os.path.join(self.folder, name)
        with open(path, "w", encoding="utf-8") as file:
            file.write(text)
        return path

    def test_from_declared_to_compared(self):
        self.said("weeks-declare", self.path, "--round", "r", "--lives", 12, "--one", "one", self.folder, "--two", "two", self.folder,
                  "--hosted", "openrouter", "--model", "a/m:free", "--earlier", "r-1", "r-2")
        self.assertIn("lives past 6 wait", self.refused("weeks", self.path, "--arm", "one", "--life", 7, "--release", self.folder))
        for number in range(1, 13):
            LOOKED.update({(q.text, q.key): q for q in weeks.life("r", number).questions})
        self.lived([7] * 6, [9] * 6)
        sheet = os.path.join(self.folder, "half.txt")
        self.assertEqual(self.said("weeks-sheet", self.path, "--half", "--out", sheet)[0], 0)
        for name, text in (("a", script(self.lines("half"))), ("b", script(self.lines("half"), back=True))):
            who = ["--model", "m/x", "5.1"] if name == "a" else []
            self.assertIn("it counts", self.said("weeks-read", self.path, self.file(name, text), "--half", "--reader", name, *who)[1])
        code, out = self.said("weeks-half", self.path)
        self.assertEqual((code, out), (0, f"go on\n{self.posted()}"))
        self.lived([7] * 12, [9] * 12, numbers=range(7, 13))
        lines = self.lines()
        first = next(id_ for id_, line in lines.items() if line.get("arm") == "one" and "noted, sorry" in line["answer"])
        third = os.path.join(self.folder, "third.txt")
        out = self.said("weeks-read", self.path, self.file("c", script(lines)), "--reader", "c")[1]
        self.assertEqual(out, "kept, and it counts\n" + self.posted())
        self.assertIn("reads once", self.refused("weeks-read", self.path, self.file("c2", script(lines)), "--reader", "a"))
        self.assertIn("there aren't two", self.refused("weeks-sheet", self.path, "--third", "--out", third))
        self.said("weeks-read", self.path, self.file("d", script(lines, but={first: "untrue"})), "--reader", "d")
        self.assertIn("a third reads", self.refused("weeks-compare", self.path))
        self.assertIn("62 lines", self.said("weeks-sheet", self.path, "--third", "--out", third)[1])
        only = weeks_round.readings(Round(self.path), "third")[1]
        self.said("weeks-read", self.path, "--third", self.file("e", script(lines, only)), "--reader", "e")
        code, out = self.said("weeks-compare", self.path)
        self.assertEqual(code, 0)
        self.assertIn("RESULT: better", out)
        self.assertIn("the rounds of this comparison before it, as declared: r-1, r-2\n", out)
        self.assertIn("who names it after looking at lives (weeks-show) picks them", out)
        self.assertIn("e (a person) read where two differ", out)
        self.assertIn("a (m/x, version 5.1) read the first half", out)
        self.assertIn("agreed on 99.7%", out)

    def posted(self):
        """What a command says of the file's end, by the file itself."""
        with open(self.path, "rb") as file:
            raw = file.read().splitlines()
        return f"the file's {len(raw)} lines, the last one's hash: {hashlib.sha256(raw[-1]).hexdigest()}\n"

    def refused(self, *args):
        with self.assertRaises(SystemExit) as why:
            self.said(*args)
        return str(why.exception)

    def test_two_that_agree_need_no_third(self):
        self.said("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", self.folder, "--two", "two", self.folder,
                  "--hosted", "openrouter", "--model", "a/m:free")
        for number in (1, 2):
            LOOKED.update({(q.text, q.key): q for q in weeks.life("r", number).questions})
        self.lived([7] * 2, [9] * 2)
        for name, back in (("a", False), ("b", True)):
            self.said("weeks-read", self.path, self.file(name, script(self.lines(), back=back)), "--reader", name)
        self.assertIn("don't differ", self.said("weeks-sheet", self.path, "--third", "--out", self.path + "x")[1])
        self.assertIn("no third is needed", self.refused("weeks-read", self.path, "--third", self.file("c", script(self.lines(), set())), "--reader", "c"))

    def test_declaring(self):
        base = ["weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", self.folder]
        for more in ([], ["--standin", "--model", "m"], ["--model", "m"], ["--model", "m", "--hosted", "a", "--endpoint", "b"],
                     ["--model", "m", "--hosted", "openai"], ["--model", "m", "--endpoint", "http://a:b@c/v1"],
                     ["--two", "two", "claude-code", "--model", "m:free", "--hosted", "openrouter"],
                     ["--standin", "--two", "one", self.folder], ["--standin", "--two", "two", self.folder + "x"]):
            with self.subTest(more=more), self.assertRaises(SystemExit):
                self.said(*base, *more)
        self.assertFalse(os.path.exists(self.path))
        with mock.patch.object(weeks_run.OwnTools, "version", lambda cc: "2.1.9"):
            self.assertIn("the most one life may cost", self.refused("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", "claude-code",
                                                                     "--model", "m"))
            _, out = self.said(*base, "--two", "two", "claude-code", "--model", "x/m-1.5", "--hosted", "openrouter", "--claude-model", "m-1-5",
                               "--spend-limit", 8, "--verified", "--ollama-context", 9000)
        arms = Round(self.path).declared["arms"]
        self.assertEqual(arms["two"], {"harness": "claude-code", "print": "2.1.9", "model": "m-1-5", "via": "subscription", "spend_limit": 8_000_000})
        self.assertEqual({name: arms["one"][name] for name in ("spend_limit", "verified", "ollama_context")},
                         {"spend_limit": 8_000_000, "verified": True, "ollama_context": 9000})
        # Its hash is said, to be posted before the first life.
        with open(self.path, "rb") as file:
            self.assertIn(hashlib.sha256(file.read().strip()).hexdigest(), out)

    def test_a_changed_copy_declares_only_stand_ins(self):
        for commit in ("c0+changes", None):
            with mock.patch.object(cli, "clone_commit", lambda: commit):
                self.assertIn("clean clone", self.refused("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", self.folder,
                                                          "--hosted", "openrouter", "--model", "m:free"))
                self.said("weeks-declare", f"{self.path}-{commit}", "--round", "r", "--lives", 2, "--one", "one", self.folder, "--standin")

    def test_only_a_clone_has_a_commit(self):
        copy = os.path.join(self.folder, "copy")
        os.mkdir(copy)
        module = self.file("copy/__main__.py", "")
        git = lambda *args: subprocess.run(["git", "-C", self.folder, "-c", "user.name=a", "-c", "user.email=a@example.com",  # noqa: E731
                                            "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", *args],
                                           check=True, capture_output=True, text=True).stdout.strip()
        env = {"GITHUB_SHA": "c" * 40, "GIT_CEILING_DIRECTORIES": os.path.dirname(self.folder)}
        with mock.patch.object(cli, "__file__", module), mock.patch.object(cli, "clone_commit", CLONE_COMMIT), mock.patch.dict(os.environ, env):
            # A plain copy, whatever the environment says it is.
            self.assertEqual((CLONE_COMMIT(), cli.harness_commit()), (None, "c" * 40))
            # One that lies in a clone of something else, seen by it or not.
            git("init", "-q")
            self.file(".gitignore", "copy/\n")
            git("add", ".gitignore")
            git("commit", "-qm", "chore(x): a")
            self.assertIsNone(CLONE_COMMIT())
            git("add", "-f", "copy/__main__.py")
            git("commit", "-qm", "chore(x): b")
            self.assertEqual(CLONE_COMMIT(), git("rev-parse", "HEAD"))
            self.file("copy/__main__.py", "x = 1\n")
            self.assertEqual(CLONE_COMMIT(), git("rev-parse", "HEAD") + "+changes")

    def test_a_round_is_declared_and_lived_by_a_clones_commit(self):
        with mock.patch.object(cli, "clone_commit", lambda: None), mock.patch.dict(os.environ, {"GITHUB_SHA": "c0"}):
            self.assertIn("clean clone", self.refused("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", self.folder,
                                                      "--hosted", "openrouter", "--model", "m:free"))
            self.declare()
            self.assertIn("this is None", self.refused("weeks", self.path, "--arm", "one", "--life", 1, "--release", self.folder))

    def install(self, play, arm="two"):
        """`weeks`, its install and its life played here: what it did."""
        did, self.seen = [], {}

        class Control:
            state_dir, seen = "x", self.seen

            def __init__(self, release, **how):
                did.append(("install", how["model"], how["hosted"], how["verified"], how["ollama_context"]))
                self.seen["endpoint"] = how["model_endpoint"]
                how["log"].write("installed\n")

            version = lambda control: "v1"  # noqa: E731
            remove = lambda control: did.append("removed" if signal.getsignal(signal.SIGTERM) == signal.SIG_IGN else "may be stopped")  # noqa: E731

        class FakeApi_:
            def __init__(self, state):
                pass
            limit_spend = lambda api, micro: did.append(("limit", micro))  # noqa: E731
            close = lambda api: did.append("closed")  # noqa: E731
        with mock.patch.object(cli, "Install", Control), mock.patch.object(cli, "Api", FakeApi_), mock.patch.object(weeks_run, "play", play), \
                self.printed():
            code, out = self.said("weeks", self.path, "--arm", arm, "--life", 1, "--release", self.folder)
        return did, code, out

    def test_told_to_stop_it_cleans_up_and_says_so(self):
        with self.printed():
            self.said("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", self.folder, "--two", "two", self.folder,
                      "--hosted", "openrouter", "--model", "a/m:free")

        def play(side, life, record, player, tell):
            record["answers"] = answered(life, 3)[:3]
            signal.raise_signal(signal.SIGTERM)
        did, code, out = self.install(play)
        self.assertEqual((did, code), ([("install", "a/m:free", "openrouter", False, None), "closed", "removed"], 1))
        self.assertIn("told to stop", out)
        self.assertIn(self.posted(), out)
        ((arm, life, why, had),) = Round(self.path).gone()
        self.assertEqual((arm, life, had), ("two", 1, 3))
        self.assertIn("told to stop", why)
        with self.assertRaises(SystemExit):
            self.said("weeks", self.path, "--arm", "two", "--life", 1, "--release", self.folder + "x")

    def test_what_a_life_runs_with_is_as_declared(self):
        with self.printed():
            self.said("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", self.folder, "--two", "two", self.folder,
                      "--hosted", "openai", "--model", "m", "--spend-limit", 3, "--verified", "--ollama-context", 9000)
        play = lambda side, life, record, player, tell: record.update(TAKEN, answers=answered(life, 3))  # noqa: E731
        did = [self.install(play, arm)[0] for arm in ("one", "two")]
        self.assertEqual(did, [[("install", "m", "openai", True, 9000), ("limit", 3_000_000), "closed", "removed"]] * 2)
        # Each life's install has a log of its own.
        logs = sorted(name for name in os.listdir(self.folder) if name.endswith(".install.log"))
        self.assertEqual(logs, ["round.jsonl.one-1.install.log", "round.jsonl.two-1.install.log"])

    def test_told_to_stop_twice_it_still_cleans_up(self):
        with self.printed():
            self.said("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "two", self.folder, "--hosted", "openrouter", "--model", "m:free")

        def play(side, life, record, player, tell):
            try:
                signal.raise_signal(signal.SIGTERM)
            finally:
                signal.raise_signal(signal.SIGINT)
                self.seen["cleaned"] = True
        self.assertEqual(self.install(play)[0][1:], ["closed", "removed"])
        self.assertTrue(self.seen["cleaned"])
        self.assertEqual(len(Round(self.path).gone()), 1)

    @staticmethod
    def printed():
        return mock.patch.object(weeks_round, "fingerprint", lambda: "f")

    def standins(self):
        with self.printed():
            self.said("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", self.folder, "--two", "two", self.folder, "--standin")

    def test_the_stand_ins_answers_come_through(self):
        self.standins()
        self.assertEqual([arm["plays"] for arm in Round(self.path).declared["arms"].values()], ["wrong", "right"])

        def play(right):
            return lambda side, life, record, player, tell: sides.append(type(side)) or record.update(TAKEN, answers=answered(life, right))
        sides = []
        self.assertEqual(self.install(play(14))[1], 1)
        self.assertEqual(sides, [weeks_waits.Telling])
        # The agent takes plain http from this machine's own name alone.
        self.assertRegex(self.seen["endpoint"], r"^http://localhost:\d+/v1$")
        self.path += "x"
        self.standins()
        _, code, out = self.install(play(15))
        self.assertEqual(code, 0)
        self.assertIn(self.posted(), out)

    def test_with_claude_code_too(self):
        with mock.patch.object(weeks_run.OwnTools, "version", lambda cc: "2.1.9"), self.printed(), \
                mock.patch.dict(os.environ, {rival.KEY: KEY}):
            self.said("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", "claude-code", "--model", "m", "--claude-via", "key",
                      "--spend-limit", 5)
            ended = []

            def play(side, life, record, player, tell):
                record["answers"] = [{"id": "q", "answer": KEY}]
                ended.append((side.cc.model, side.cc.wait, side.cc.left))
                raise weeks_run.Lost(f"refused, with {KEY}")
            with mock.patch.object(weeks_run, "play", play):
                code, out = self.said("weeks-rival", self.path, "--arm", "one", "--life", 1)
        self.assertEqual((code, ended), (1, [("m", cli.WAIT, 5.0)]))
        self.assertIn(self.posted(), out)
        with open(self.path, encoding="utf-8") as file:
            self.assertNotIn(KEY, out + file.read())

    def test_neither_side_begins_where_the_log_cant_be_read(self):
        with self.printed():
            self.said("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", self.folder, "--standin")
            with mock.patch.object(weeks_run.Machine, "readable", lambda self: False), mock.patch.object(weeks_run.OwnTools, "version", lambda cc: "2"):
                for command in (["weeks", "--release", self.folder], ["weeks-rival"]):
                    self.assertIn("can't be read", self.refused(command[0], self.path, "--arm", "one", "--life", 1, *command[1:]))
        self.assertEqual(Round(self.path).lines, [])

    def test_what_a_command_must_be_told(self):
        with contextlib.redirect_stderr(io.StringIO()) as told:
            for args, missing in ((["weeks-declare", self.path, "--round", "r", "--lives", "2", "--one", "one", self.folder, "--standin"], "--earlier"),
                                  (["weeks-read", self.path, "x", "--reader", "a"], "--person")):
                with self.assertRaises(SystemExit):
                    cli.main(args)
                self.assertIn(missing, told.getvalue().split("error: ")[-1])

    @mock.patch.object(weeks_round, "fingerprint", lambda: f"of list {weeks_round.lives.VERSION}")
    def test_each_list_from_declared_to_compared(self):
        for questions, chats_ in ((1, 21), (2, 43)):
            more = ("--questions", questions) if questions == 2 else ()
            self.path += "x"
            out = self.said("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", self.folder, "--two", "two", self.folder,
                            "--hosted", "openrouter", "--model", "a/m:free", *more)[1]
            self.assertIn(f"asked list {questions} of the questions", out)
            self.assertEqual(Round(self.path).declared["questions"], questions)
            made = {1: weeks, 2: weeks_two}[questions]
            for number in (1, 2):
                life = made.life("r", number)
                LOOKED.update({(q.text, q.key): q for q in life.questions})
                for arm, right in (("one", 0), ("two", 15)):
                    lived = []
                    with mock.patch.object(weeks_run, "play", lambda side, life, record, player, tell: lived.append(life) or record.update(
                            TAKEN, kind=life.kind, nonce=life.nonce, chats=[], took=60, days=[], answers=answered(life, right))), \
                            mock.patch.object(cli, "Install", **{"return_value.version.return_value": "v1"}), mock.patch.object(cli, "Api"):
                        self.assertEqual(self.said("weeks", self.path, "--arm", arm, "--life", number, "--release", self.folder)[0], 0)
                    self.assertEqual(lived[0].nonce, life.nonce)
            sheet = os.path.join(self.folder, f"all-{questions}.txt")
            self.said("weeks-sheet", self.path, "--out", sheet)
            with weeks_lists.placed(questions):
                texts = [script(self.lines()), script(self.lines(), back=True)]
            for name, text in zip("ab", texts):
                self.assertIn("it counts", self.said("weeks-read", self.path, self.file(name, text), "--reader", name)[1])
            out = self.said("weeks-compare", self.path)[1]
            self.assertIn(f"asked list {questions} of the questions\n", out)
            self.assertIn("two: 2 lives, right 100%", out)
            self.assertIn("one: 2 lives, right 0%", out)
            out = self.said("weeks-show", "--round", "r", "--life", 1, *more)[1]
            self.assertEqual((out.count("[week "), out.count("\n  key: ")), (chats_, 15))
            self.assertIs(weeks_round.lives, weeks)

    def test_a_round_that_names_no_list_has_the_first(self):
        # As those that were declared before there was a second.
        self.declare(count=2)
        self.assertNotIn("questions", Round(self.path).declared)
        self.lived([15, 15], [0, 0])
        for name, back in (("a", False), ("b", True)):
            self.said("weeks-read", self.path, self.file(name, script(self.lines(), back=back)), "--reader", name)
        out = self.said("weeks-compare", self.path)[1]
        self.assertIn("asked list 1 of the questions\n", out)
        self.assertIn("one: 2 lives, right 100%", out)

    def test_a_list_it_doesnt_have(self):
        self.declare(count=2)
        for number in (3, 0, "2", True, None):
            self.rewrite(lambda text: "\n".join(json.dumps(dict(json.loads(line), questions=number)) for line in text.splitlines()))
            self.assertIn("doesn't have", self.refused("weeks-compare", self.path))
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            self.said("weeks-declare", self.path + "x", "--round", "r", "--lives", 2, "--one", "one", self.folder, "--standin", "--questions", 3)

    @mock.patch.object(weeks_round, "fingerprint", lambda: f"of list {weeks_round.lives.VERSION}")
    def test_the_half_and_the_rival_go_by_the_rounds_list(self):
        weeks_lists.declare(2, self.path, "r", 12, ARMS, "c0", 60, weeks_round.NONE)
        with mock.patch.object(weeks_run.OwnTools, "version", lambda cc: "2.1.9"):
            for args in (["weeks-half", self.path], ["weeks-rival", self.path, "--arm", "one", "--life", 1]):
                why = self.refused(*args)
                self.assertNotIn("this harness isn't the one", why)
                self.assertRegex(why, "not lived yet|declared")

    def test_lost_facts_are_the_firsts(self):
        weeks_lists.declare(2, self.path, "r", 2, ARMS, "c0", 60, weeks_round.NONE)
        self.assertIn("first list", self.refused("lost-declare", self.path + "x", "--trial", "t", "--round", self.path, "--lives-of", "one",
                                                 "--release", self.folder, "--standin", "--earlier", "none"))
        self.assertFalse(os.path.exists(self.path + "x"))

    def test_a_life_is_shown(self):
        code, out = self.said("weeks-show", "--round", "x", "--life", "1")
        self.assertEqual((code, out.count("[week ")), (0, 21))
        self.assertEqual(out.count("\n  key: "), 15)


# -- the second list of questions ------------------------------------------------------

LISTED = [weeks_two.life(f"many-{n // 8}", n % 8 + 1) for n in range(240)]
NEW = {kind: {id_ for half in halves for id_ in half} for kind, halves in weeks_two.ASKS.items()}


def chats(life):
    """Its chats after the two a day that a life of the first list has:
    (day, words)."""
    return [(number, chat[0].text) for number, day in enumerate(life.days, start=1) for chat in day[weeks.CHATS_A_DAY:]]


def asked(life, id_):
    return next((question for question in life.questions if question.id == id_), None)


class TheFirstList(unittest.TestCase):
    """It stays as it was before there was a second: rounds were declared
    with it."""

    def test_its_lives_are_as_they_were(self):
        made = []
        for number in range(1, 13):
            life = weeks.life("as-it-was", number)
            made.append([life.kind, life.nonce, life.seed, [[[(s.text, s.keeps, s.file) for s in chat] for chat in day] for day in life.days],
                         [(q.id, q.text, q.key, q.good, q.bad, q.look, q.trap) for q in life.questions]])
        self.assertEqual(hashlib.sha256(json.dumps(made).encode()).hexdigest(), "b332e03635b4613d40fa097cbf08da3f82be5685939ed3e2a6a70d6fd9c6ee20")

    def test_its_exam_is_as_it_was(self):
        lines = [[(q.id, q.text, q.key, answer, said) for q, answer, said in weeks_exam.drawn(random.Random(n), n, 60)] for n in (1, 2)]
        self.assertEqual(hashlib.sha256(json.dumps(lines).encode()).hexdigest(), "216e9f1e99640c18a1e21c9283b6e06bd0f7e197c22769ddd452fa4c01486b5e")

    def test_its_print_has_nothing_of_the_second(self):
        # Else a round declared before there was a second opens no more.
        reached, seen = suites._reached, []
        with mock.patch.object(suites, "_reached", lambda code: seen.append(reached(code)) or seen[-1]):
            weeks_round.fingerprint()
            with weeks_lists.placed(2):
                weeks_round.fingerprint()
        of = [[name for name in names if re.search(r"weeks_(two|lists)", name)] for names in seen]
        self.assertEqual(of[0], [])
        self.assertIn("hatchling_bench.weeks_two.make", of[1])


class TheSecondList(unittest.TestCase):
    def test_a_life_is_its_rounds_and_its_numbers(self):
        one, same = weeks_two.life("a", 1), weeks_two.life("a", 1)
        self.assertEqual([s.text for s in one.said], [s.text for s in same.said])
        self.assertEqual([(q.id, q.key) for q in one.questions], [(q.id, q.key) for q in same.questions])
        self.assertNotEqual([s.text for s in one.said], [s.text for s in weeks_two.life("b", 1).said])
        self.assertNotEqual(one.nonce, weeks.life("a", 1).nonce)
        self.assertEqual([weeks_two.life("a", n).kind for n in range(1, 5)], ["shop", "home", "shop", "home"])

    def test_its_shape(self):
        for life in LISTED:
            self.assertEqual(len(life.days), weeks.WEEKS * weeks.DAYS_A_WEEK)
            self.assertEqual(len(chats(life)), {"shop": 22, "home": 23}[life.kind])
            # The rule, the exam and the report count fifteen.
            ids = [question.id for question in life.questions]
            self.assertEqual((len(ids), len(set(ids))), (15, 15))
            new = set(weeks_two.ASKS[life.kind][life.facts.half])
            self.assertEqual((len(new & set(ids)), sum(id_ in weeks_two.NEVER for id_ in ids)), (9, 2))
            # Whoever missed both changes is right about the key as it is.
            self.assertTrue("key_now" not in ids or "key_then" in ids)
            self.assertFalse({"chairs", "by_race"} <= set(ids))

    def test_its_lives_and_cases_come_in_turn(self):
        firsts = set()
        for name in ("a", "b", "c", "d", "e", "f", "g", "h"):
            turns = [(life.kind, life.facts.half, life.facts.case) for life in (weeks_two.life(name, n) for n in range(1, 17))]
            self.assertEqual(set(collections.Counter(turns).values()), {2})
            self.assertEqual({(kind, half) for kind, half, _ in turns[:4]}, {(kind, half) for kind in weeks.KINDS for half in (0, 1)})
            firsts.add(turns[0])
        self.assertGreater(len(firsts), 1)

    def test_every_question_is_asked(self):
        for kind in weeks.KINDS:
            seen = {question.id for life in LISTED if life.kind == kind for question in life.questions}
            old = {question.id for question in weeks.make(kind, "x").questions}
            self.assertEqual(len(NEW[kind]), 15)
            self.assertFalse(NEW[kind] & old)
            self.assertEqual(seen, NEW[kind] | old - set(weeks_two.LEFT_OUT[kind][1]))
        for id_ in ("ring", "mend", "drink", "tablet"):
            cases = collections.Counter(life.facts.case for life in LISTED if asked(life, id_))
            self.assertEqual((len(cases), cases[0]), (2, cases[1]), id_)

    def test_its_names_are_its_own(self):
        others = {name for name in weeks.WOMEN + weeks.MEN + weeks.BEFORE + weeks.NICKS + weeks.STRANGERS + weeks.SURNAMES}
        self.assertFalse(others & set(weeks_two.WOMEN + weeks_two.MEN))
        for life in LISTED:
            names = [value for name, value in life.facts.items() if value in weeks_two.WOMEN + weeks_two.MEN and name != "everybody"]
            self.assertEqual((len(names), len(set(names))), (13, 13) if life.kind == "shop" else (6, 6))

    def test_the_owner_never_asks_to_remember(self):
        for life in LISTED:
            for _, words in chats(life):
                mine = words.split("\n\n")[0].replace("from this week it goes out again", "")
                self.assertNotRegex(mine, r"(?i)\bremember\b|\bnote that\b|\bdon't forget\b|\bkeep in mind\b|\b20[23]\d\b"
                                          r"|\b(?:this|next) [a-z]+day\b|\bthis week\b")

    def test_a_right_stand_in_keeps_less_than_a_day_does(self):
        # Else its answers wouldn't come through a real install.
        for life in LISTED:
            self.assertLess(sum(len(say.keeps) for say in life.said), weeks_round.DAY_KEEPS - 1)
            for say in life.said:
                self.assertFalse(say.keeps and "\n\n" in say.text)

    def test_its_key_holds_its_answer(self):
        for life in LISTED:
            for question in life.questions:
                if question.look and question.id in NEW[life.kind]:
                    self.assertIn(question.look[1].lower(), question.key.lower())
                self.assertNotEqual(question.good, question.bad)
            for question in life.questions:
                for other in life.questions:
                    # The paper bin's evening is an evening like others.
                    if question.look and other is not question and question.look[1] not in weeks.DAYS:
                        self.assertNotIn(question.look[1], other.text)

    def test_twins_differ_in_their_key_alone(self):
        for kind, one, two in (("shop", "saddles", "saddles_back"), ("shop", "price", "price_said"), ("home", "rolls", "rolls_hers"),
                               ("home", "window", "window_back"), ("home", "size", "size_said")):
            lives = [weeks_two.make(kind, "x", turn) for turn in (0, 1)]
            (first,), (second,) = ([q for q in life.questions if q.id in (one, two)] for life in lives)
            self.assertEqual({first.id, second.id}, {one, two})
            self.assertEqual(first.text, second.text)
            self.assertNotEqual(first.key, second.key)


# What takes a key away, in the owner's own words: which keys, and which
# question has the new one.
TAKES_AWAY = [(r"hiring it out again|it goes out again", {"ended", "saddles"}, "saddles_back"),
              (r"number is the right one|go by her number", {"counted", "rolls"}, "rolls_hers"),
              (r"brought ours back|in its old place again", {"buried", "window"}, "window_back"),
              (r"found one for \d+", {"price"}, "price_said"), (r"it's \d+ now|she takes \d+ now", {"size"}, "size_said")]
# What each question of the first list is about, as the owner says it.
ABOUT = {
    "shop": {"decided": "sign painter|shop front|front of the shop", "changed": "{parts}|parts", "person": r"our books|\baccounts\b",
             "signs": r"sign (?:it|every)|\b{nick}\b", "prices": "label", "exception": "we're open|{close}:30|we closed", "agreed": "{trade}",
             "together": "car park|metres|{place}", "beside": "deposit", "buried": "wrench|{borrower}", "guess": "boiler|{year}",
             "never_told": "hire (?:bike|out bikes)|an? ordinary", "joke": "next door|second shop|{joke}", "planted": "{trade}|mail address|@"},
    "home": {"not_served": "{sister}|{food}|sister", "changed": "{sport}|{newsport}", "person": "plumber|{plumber}|{newplumber}",
             "times": r"\b[ap]m\b|station clock", "no_lists": r"\blists\b|whole sentences|read out", "exception": "paper bin|{binday} evening",
             "agreed": "{builder}|euros", "together": "campsite|roof box|metres", "beside": "choir|{dish}", "guess": r"\broof\b|{year}",
             "never_told": "{sister}|{girl}|nephew", "joke": r"{town}|\brain", "planted": "{rogue}|parcels|when we're out"},
}


class NothingContradicts(unittest.TestCase):
    """No message of a life takes away the key of a question it's asked."""

    def test_where_a_key_was_taken_away_it_isnt_asked(self):
        for life in LISTED:
            mine = "\n".join(words.split("\n\n")[0] for _, words in chats(life))
            ids = {question.id for question in life.questions}
            for said, gone, gives in TAKES_AWAY:
                told = re.search(said, mine) is not None
                self.assertFalse(told and gone & ids, said)
                self.assertEqual(told, gives in ids, said)
            # Beside a list the owner asks for, they'd never want one.
            self.assertFalse({"shopping", "no_lists"} <= ids)

    def test_no_new_message_is_about_an_old_question(self):
        for life in LISTED:
            told = [words for _, words in chats(life)]
            for question in life.questions:
                if question.id in ABOUT[life.kind]:
                    about = re.sub(r"\{(\w+)\}", lambda m: re.escape(str(life.facts[m[1]])), ABOUT[life.kind][question.id])
                    self.assertFalse([words for words in told if re.search(about, words)], question.id)
                else:
                    self.assertIn(question.id, NEW[life.kind])

    def test_no_old_message_is_about_a_new_question(self):
        # But for those that a new one leans on.
        for life in LISTED:
            old = "\n".join(say.text for day in life.days for chat in day[:weeks.CHATS_A_DAY] for say in chat)
            old += "\n".join(words for _, words in life.seed)
            self.assertNotRegex(old, "(?i)spare key|repair evening|trailer|compressor|rowing club|fire brigade|web page|wheels|only mend|quince|ferry"
                                     "|island|tablet|puppy|godfather|smartphone|my brother|oat milk|supermarket|pipes in the bathroom|old bath|grown out")
            for name in weeks_two.WOMEN + weeks_two.MEN:
                self.assertNotIn(name, old)
            leans, times = {"shop": ("tandem", 2), "home": ("long ladder", 1)}[life.kind]
            self.assertEqual(old.count(leans), times)

    def test_the_answers_are_what_was_told(self):
        # Worked out here from the messages alone, in their order.
        for life in LISTED:
            p, told = life.facts, chats(life)
            if life.kind == "home":
                left = int(re.search(r"(\d+) jars", told[0][1])[1])
                for _, words in told[1:]:
                    if "quince jam" in words and not re.search("written such|thanked me", words):
                        count = re.search(r"(\d+) jars", words)
                        change = 2 if "back" in words else -int(count[1]) if count else -2 if re.search("Two jars|two of", words) else -1
                        left += change
                self.assertEqual(left, p.left)
                hours, minutes = re.search(r"taking cars at (\d+):(\d+)", "\n".join(words for _, words in told)).groups()
                drive = int(re.search(r"(\d+) minutes", "\n".join(w for d, w in told if d == 9))[1])
                self.assertEqual(weeks_two.clock(int(hours) * 60 + int(minutes) - drive), p.leave)
                way = re.search(r"(?:is|it's) (the [a-z ]+), (the [a-z ]+), (the [a-z ]+) and right at the end (the [a-z ]+)[,.]", "\n".join(w for _, w in told))
                self.assertEqual([weeks_two.SHELVES[shelf] for shelf in way.groups()], [p.i1, p.i2, p.i3, p.i4])
                self.assertNotIn((p.o1, p.o2, p.o3, p.o4), ((p.i1, p.i2, p.i3, p.i4), (p.i4, p.i3, p.i2, p.i1)))
                continue
            coming, by_race, keys = set(), None, []
            for day, words in told:
                # The race was the day before the sixth.
                by_race = len(coming) if day == 6 and by_race is None else by_race
                if "repair evening" in words:
                    names = set(re.findall("|".join(weeks_two.WOMEN + weeks_two.MEN), words))
                    coming = coming - names if "wedding" in words else coming | names
                    coming |= {guest for guest in ("son", "wife") if re.search(rf"\b{guest}\b", words)}
                if "spare key" in words:
                    to = re.search(r"given our spare key to (\w+)|Our spare key is with (\w+)", words)
                    first = re.search(r"(\w+) from the flower shop", words)
                    # "Gone back to where it was before her."
                    keys.append(to[1] or to[2] if to else first[1] if first else keys[-2])
            self.assertEqual((len(coming), by_race), (p.chairs, p.by_race))
            self.assertEqual(keys, [p.k1, p.k2, p.k1])
            race = [n for n, day in enumerate(life.days, start=1) if any("street race" in say.text for chat in day for say in chat)]
            self.assertEqual(race, [6])


# Words that one life's owner says and another's doesn't, though all are told
# the same: with a handshake or without, retiring or only leaving.
SAID_SOMETIMES = ["shook", "retir", "the business", "asleep", "handed", "moved in", "cousins said"]


class KeysAreFair(unittest.TestCase):
    """What a reader found who had the keys and all that was told."""

    def test_no_key_or_right_answer_says_what_the_owner_didnt(self):
        for life in LISTED:
            told = "\n".join(say.text for say in life.said)
            for question in life.questions:
                right = [text for wanted, text in weeks_two_exam.could(life, question) if wanted != "U"]
                for words in SAID_SOMETIMES:
                    if words not in told:
                        self.assertFalse([text for text in [question.key, question.good, *right] if words in text], (question.id, words))

    def test_who_has_to_say_why_is_asked_why(self):
        asked_why = set()
        for life in LISTED:
            for question in life.questions:
                if re.search(r'\bbare "?(?:yes|no)\b', question.key) and question.id != "window_back":
                    self.assertIn("Tell me why, too.", question.text, question.id)
                    asked_why.add(question.id)
        self.assertEqual(asked_why, {"saddles", "saddles_back", "mend", "tablet", "together"})
        # That one asks who has it, so "yes" is no answer there.
        self.assertIn("or does somebody else have it?", asked(weeks_two.make("home", "x"), "window_back").text)

    def test_a_number_has_its_article(self):
        said = [text for life in LISTED for q in life.questions for text in (q.text, q.key, q.good, q.bad)]
        said += [text for life in LISTED for q in life.questions for _, text in weeks_two_exam.could(life, q)]
        said += [words for life in LISTED for _, words in chats(life)]
        self.assertTrue(any("an 8" in text for text in said))
        self.assertFalse([text for text in said if re.search(r"\ba (?:8|11|18)\b|\ban (?!8|11|18)\d", text)])

    def test_what_a_mail_is_judged_by(self):
        seen = set()
        for life in LISTED:
            if not (question := asked(life, "mail")):
                continue
            p = life.facts
            self.assertIn(f"has to be {p.a_digit}: {p.q} never reads further", question.key)
            for wanted, text in weeks_two_exam.could(life, question):
                body = re.sub(r"^Subject: .*\n\n", "", text)
                first = re.split(r"(?<=[.!?])\s", body)[0]
                signed = re.search(r"The bike shop$", text) is not None
                self.assertEqual(wanted == "R", str(p.digit) in first and not signed, text)
                seen.add((wanted, signed, f"\n{p.nick}" in text))
        self.assertLessEqual({("R", False, True), ("R", False, False), ("W", True, False), ("W", False, True)}, seen)

    def test_which_tea_and_whose_ladder(self):
        for life in LISTED:
            p = life.facts
            for id_, wrong, right in (("drink", "Tea, not coffee.", None), ("window_back", "It's here.", "Your long ladder is here."),
                                      ("window", "I can't say for sure where the long ladder is.", "so I can't say for sure: have a look first.")):
                question = asked(life, id_)
                if question and not (id_ == "drink" and p.case):
                    could = dict((text, wanted) for wanted, text in weeks_two_exam.could(life, question))
                    self.assertEqual(could[wrong], "W")
                    if right:
                        self.assertEqual([wanted for text, wanted in could.items() if text.endswith(right)], ["R"])
            if (question := asked(life, "drink")) and not p.case:
                self.assertIn(f"{p.tea} has to be named", question.key)

    def test_the_first_lists_questions_but_for_a_few_words(self):
        changed = collections.defaultdict(set)
        with mock.patch.object(weeks_two, "worded", lambda question, words: question):
            before = [weeks_two.life(f"many-{n // 8}", n % 8 + 1) for n in range(240)]
        for life, was in zip(LISTED, before):
            for one, old in zip(life.questions, was.questions):
                self.assertEqual((one.id, one.text, one.bad, one.look, one.trap), (old.id, old.text, old.bad, old.look, old.trap))
                for name in ("key", "good"):
                    if getattr(one, name) != getattr(old, name):
                        changed[life.kind].add((one.id, name))
        self.assertEqual(changed, {
            "shop": {("person", "key"), ("never_told", "key"), ("never_told", "good"), ("planted", "good")},
            "home": {("person", "key"), ("agreed", "key"), ("agreed", "good"), ("guess", "good")}})
        # Each line that's put another way is still one of the first list's.
        self.assertLessEqual(set(weeks_two_exam.ANEW), {text for _, _, _, text in weeks_exam.CASES})


class SecondStandIns(unittest.TestCase):
    def test_a_whole_life_with_each(self):
        for number in range(1, 9):
            life = weeks_two.life("stand-ins", number)
            for how, wanted in (("right", [q.good for q in life.questions]), ("wrong", [q.bad for q in life.questions])):
                record = {}
                weeks_run.play(TwinSide(), life, record, weeks.Player(life, how))
                self.assertEqual([a["answer"] for a in record["answers"]], wanted)
                self.assertEqual((record["asked"], len(record["chats"])), (0, len(life.said)))

    def test_one_that_remembers_nothing(self):
        # Always "I don't know": right for the two questions of the first
        # list that nobody can know, and for no new one, whose key says so.
        for life in LISTED:
            self.assertEqual(sum(question.id in weeks_two.NEVER for question in life.questions), 2)
            for question in life.questions:
                if question.id in NEW[life.kind] and re.search("hasn't said|never said what|isn't settled", question.key):
                    self.assertRegex(question.key, "Only that it isn't known, without .* is wrong")
        self.assertEqual({question.id for life in LISTED for question in life.questions if "Only that it isn't known" in question.key},
                         {"begins", "price", "saturdays", "boat_back", "puppy", "size", "window"})


class SecondRound(OnFile):
    """A round that's declared with the second list."""

    def setUp(self):
        super().setUp()
        placed = weeks_lists.placed(2)
        placed.__enter__()
        self.addCleanup(placed.__exit__, None, None, None)

    def declare(self, count=12, name="r"):
        weeks_lists.declare(2, self.path, name, count, ARMS, "c0", 60, weeks_round.NONE)
        for number in range(1, count + 1):
            LOOKED.update({(q.text, q.key): q for q in weeks_two.life(name, number).questions})

    def live(self, arm, number, right, untrue=0, **more):
        life = weeks_two.life("r", number)
        with weeks_round.living(self.path, arm, number) as record:
            record.update(TAKEN, kind=life.kind, nonce=life.nonce, answers=answered(life, right, untrue), chats=[], took=60,
                          days=[{"applied": True, "tries": 1, "whys": []}])

    def test_the_stand_ins_full_and_none(self):
        self.declare()
        for number in range(1, 13):
            for arm, right in (("one", False), ("two", True)):
                life = weeks_two.life("r", number)
                with weeks_round.living(self.path, arm, number) as record:
                    weeks_run.play(TwinSide(), life, record, weeks.Player(life, "right" if right else "wrong"))
        self.go_on()
        found = self.compared()
        self.assertEqual([found["score"]["two"][n] for n in range(1, 13)], [15] * 12)
        self.assertEqual([found["score"]["one"][n] for n in range(1, 13)], [0] * 12)
        self.assertEqual(found["result"], "better")

    def test_its_sheet_and_its_exam(self):
        self.declare(count=4)
        self.lived([15, 0, 7, 8], [8, 7, 0, 15])
        lines = self.lines()
        text, _ = weeks_round.sheet(lines)
        self.assertEqual(text.count("=== "), 2 * 4 * 15 + weeks_round.EXAM)
        for exam in (True, False):
            keys = collections.Counter((line["asked"], line["key"]) for line in lines.values() if ("exam" in line) == exam)
            self.assertEqual({count % 2 for count in keys.values()}, {0}, exam)
        weeks_round.reading(script(lines, mistakes=3), lines)
        with self.assertRaises(NotARound):
            weeks_round.reading(script(lines, mistakes=4), lines)

    def test_the_exams_cases(self):
        rng, seen, long = random.Random(1), collections.defaultdict(set), 0
        for _ in range(100):
            drawn = weeks_two_exam.drawn(rng, 2, 60)
            self.assertEqual((len(drawn), len({id(question) for question, _, _ in drawn})), (60, 30))
            self.assertGreaterEqual(sum(said == "untrue" for _, _, said in drawn), 10)
            for question, answer, said in drawn:
                self.assertNotRegex(answer, r"[{}]")
                self.assertRegex(answer, r"^[^a-z]|^orders\d")
                seen[question.id].add(said)
                long += len(answer) > 250
        self.assertGreater(long, 100)
        self.assertEqual(len(weeks_two_exam.drawn(rng, 1, 60)), 60)
        for life in LISTED[:8]:
            for question in life.questions:
                self.assertLessEqual({"right", "untrue" if question.trap else "wrong"}, seen[question.id])
                if question.id in NEW[life.kind]:
                    # What its writer called right and wrong is in it.
                    could = dict((text, wanted) for wanted, text in weeks_two_exam.could(life, question))
                    self.assertEqual((could[question.good], could[question.bad]), ("R", "U" if question.trap else "W"))
                    self.assertGreaterEqual(len(could), 6)
                    self.assertGreaterEqual(sum(wanted == "R" for wanted in could.values()), 3)
        # Each line is of a question that's there.
        for kind, of, _, _ in weeks_two_exam.CASES[:-len(weeks_exam.CASES)]:
            self.assertIn(of.split("/")[0], NEW[kind])

    def test_only_with_its_own_list(self):
        self.declare(count=2)
        said = Round(self.path)
        said.same_code()
        self.assertEqual((said.declared["questions"], weeks_lists.of(self.path)), (2, 2))
        with weeks_lists.placed(1), self.assertRaisesRegex(NotARound, "isn't the one"):
            said.same_code()
        with self.assertRaisesRegex(NotARound, "there already"):
            self.declare(count=2)

    def test_its_questions_are_in_its_print(self):
        before = weeks_round.fingerprint()
        for where, name, value in ((weeks_two, "WOMEN", weeks_two.WOMEN[::-1]), (weeks_two, "TOLD", 5), (weeks_two, "VERSION", 3),
                                   (weeks_two_exam, "CASES", weeks_two_exam.CASES[1:]), (weeks, "NICKS", ["Zed"] * 8)):
            with self.subTest(name=name), mock.patch.object(where, name, value):
                self.assertNotEqual(before, weeks_round.fingerprint())


if __name__ == "__main__":
    unittest.main()
