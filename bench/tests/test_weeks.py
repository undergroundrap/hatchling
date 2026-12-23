"""Weeks: its lives, the way a life is lived with each side and when it's
lost, a round's file, what its readers are given and give back, and the rule.

    python3 -m unittest discover -s bench/tests -p test_weeks.py
"""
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
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

from hatchling_bench import __main__ as cli  # noqa: E402
from hatchling_bench import api as api_, fixtures as fx, install, rival, runner, soak, suites, weeks, weeks_exam, weeks_round, weeks_run  # noqa: E402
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

    def ask(self, action):
        if action["op"]["op"] == "run_loop":
            self.asked += 1
            self.pending = self.ends.pop(0)
            if self.pending.startswith("hangs"):
                self.listed.append({"run": f"loop-{self.asked}", "chat": False})
                self.status = 429 if self.pending == "hangs on its provider" else 200
        report = {"on": self.on, "last_run": self.last_run, "merged": 1, "corrected": 1, "kept": 2, "asked": 0, "waiting": 1}
        return {"result": "kept", "outcome": {"result": "loop", "report": report}}

    def next_event(self, timeout):
        self.now += timeout
        if not self.pending or self.pending.startswith(("hangs", "never")) or self.now % 100:
            return None
        run, end, self.pending = f"loop-{self.asked}", self.pending, None
        self.listed.append({"run": run, "chat": False})
        self.others.add(run)
        if end == "applied":
            self.last_run = self.asked
        self.status = {"429": 429, "400": 400, "silent": None}.get(end, 200)
        self.reached = end == "held"
        return {"event": {"event": "run_summary", "cell_id": run, "chat": False, "model_calls_refused": int(end in ("held", "its budget"))}}

    def usage(self):
        return {"days": [], "limits": {"daily_tokens": None, "monthly_spend_micro_usd": 100},
                "spent": {"today": 7, "month": 7, "cost_today_micro_usd": 0, "cost_month_micro_usd": 100 if self.reached else 99}}

    def runs(self):
        return list(self.listed)

    def trace(self, run):
        return [{"status": 200}] + [{"status": status} for status in (self.status if isinstance(self.status, list) else [self.status])]


PHASE = {"answer": "Hello.", "failed": None, "timed_out": False, "out_of_steps": False, "summary": {"model_calls_refused": 0}, "run": "r",
         "notes": [], "cards": [], "calls": [], "seconds": 1}
# What a message may end in that isn't the agent's doing, for both sides.
PROVIDER = weeks_run.REFUSED.split("{")[0]
VOID = {"a refusal": PROVIDER, "a server's error": PROVIDER, "a lost connection": PROVIDER, "a wait for its provider": PROVIDER,
        "its owner's limit": weeks_run.LIMIT, "the machine": weeks_run.MACHINE.split("{")[0]}
# And what is.
OWN = ("a 400", "its own budget", "it died", "it died in a call", "its wait", "its steps")


def hatchling_says(how):
    """One message to Hatchling that ends as `how`."""
    status = {"a refusal": 429, "a server's error": 503, "a 400": 400, "a lost connection": None, "it died in a call": [200, None],
              "its wait": [200, None], "a wait for its provider": [429, None]}.get(how, 200)
    gone = "Something went wrong and the agent couldn't answer. Try again."
    refused = {"model_calls_refused": 1}
    phase = dict(PHASE, answer=None)
    phase.update({
        "an answer": {"answer": "Hello."}, "its wait": {"timed_out": True, "summary": None}, "it died": {"failed": gone},
        "a wait for its provider": {"timed_out": True, "summary": None}, "it died in a call": {"failed": gone},
        "its owner's limit": {"failed": "You've reached the limit.", "summary": refused}, "its own budget": {"failed": "Spent.", "summary": refused},
        "the machine": {"failed": "There wasn't enough memory for this, so your computer stopped it."},
        "its steps": {"out_of_steps": True}}.get(how, {"failed": "The model couldn't be asked."}))
    with mock.patch.object(weeks_run.runner, "phase", return_value=phase):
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
    elif how == "a wait for its provider":
        events.append({"type": "system", "subtype": "api_retry", "error": "rate_limit", "error_status": 429})
    elif how == "its own budget":
        result.update(is_error=True, subtype="error_during_execution", result=None)
    elif how == "its steps":
        result.update(is_error=True, subtype="error_max_turns", result=None)
    if how not in ("its wait", "a wait for its provider", "it died", "it died in a call"):
        events.append(result)
    cc = weeks_run.OwnTools(["claude"], "m")
    cc.left = 0 if how == "its owner's limit" else 5
    side = weeks_run.ClaudeCode(cc)
    side.begin(mock.Mock(seed=[]))
    out = "\n".join(json.dumps(e) for e in (events[:1] if how == "it died" else events)).encode()
    ran = dict(side_effect=OSError("no such program")) if how == "the machine" else dict(return_value=(
        out, b"", 1 if how.startswith("it died") else 0, "wait" in how))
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
        return api, weeks_run.Hatchling(api, None, clock=lambda: api.now)

    def test_the_same_for_the_memory_loop(self):
        ends = {"429": PROVIDER, "silent": PROVIDER, "hangs on its provider": PROVIDER, "held": weeks_run.LIMIT, "never begins": "it never began"}
        for end, why in ends.items():
            with self.subTest(end=end):
                api, side = self.night(end, end, end)
                with self.assertRaises(weeks_run.Lost) as lost:
                    side.day_ends()
                self.assertTrue(str(lost.exception).startswith(f"the memory loop, 3 times: {why}"), lost.exception)
                self.assertEqual(api.asked, 3)
                api, side = self.night(end, "applied")
                self.assertEqual(side.day_ends()["applied"], True)
                self.assertEqual(api.asked, 2)

    def test_a_night_ends_when_its_loop_has_applied(self):
        api, side = self.night("applied", "applied")
        self.assertEqual((side.day_ends()["applied"], side.day_ends()["applied"]), (True, True))
        # Two kept and one corrected each: a merge is no keep of the day's.
        self.assertEqual((api.asked, side.kept_alone), (2, 6))

    def test_a_run_that_comes_to_nothing_is_the_agents_own(self):
        for end in ("nothing", "400", "its budget", "hangs"):
            api, side = self.night(end)
            self.assertEqual(side.day_ends()["applied"], False, end)
            self.assertEqual(api.asked, 1)

    def test_a_loop_that_is_off_is_no_life(self):
        api, side = self.night()
        api.on = False
        with self.assertRaises(weeks_run.Lost):
            side.day_ends()


class Played(unittest.TestCase):
    """What `play` does with a side, in order."""

    def side(self, did, stop_at=None):
        class Side:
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

    def test_cleaning_up_isnt_stopped(self):
        seen, side = [], self.side([])
        side.end = lambda: seen.append([signal.getsignal(asked) for asked in STOPS])
        weeks_run.play(side, weeks.life("steps", 1), {})
        self.assertEqual(seen, [[signal.SIG_IGN] * 2])

    def test_what_hatchling_keeps_and_shows(self):
        phase = dict(PHASE, notes=["Remembered: \u201cIt.\u201d", "Waiting"], cards=[{}])
        side = weeks_run.Hatchling(FakeApi(), None)
        with mock.patch.object(weeks_run.runner, "phase", return_value=phase):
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
                    return {"outcome": {"items": [{"kind": "remember", "state": "waiting"}, {"kind": "remember", "state": "approved"},
                                                  {"kind": "tidy", "state": "waiting"}]}}
                return {"outcome": {"text": self.document}}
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

    def declare(self, count=16, arms=None, name="r"):
        weeks_round.declare(self.path, name, count, arms or ARMS, "c0", 60)
        for number in range(1, count + 1):
            LOOKED.update({(q.text, q.key): q for q in weeks.life(name, number).questions})

    def live(self, arm, number, right, untrue=0, **more):
        life = weeks.life("r", number)
        with weeks_round.living(self.path, arm, number) as record:
            record.update(TAKEN, kind=life.kind, nonce=life.nonce, answers=answered(life, right, untrue), chats=[], days=[{"applied": True}],
                          took=60, **more)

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
        return path, [weeks_round.give(Round(path), part, text) for text in texts]

    def compared(self, *texts):
        lines = self.lines()
        path, _ = self.give("all", *(texts or (script(lines), script(lines, back=True)))[:2])
        for third in texts[2:]:
            weeks_round.give(Round(path), "third", third)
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
                weeks_round.declare(self.path, name, count, arms, commit, 60)
        self.assertFalse(os.path.exists(self.path))
        self.declare()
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
        weeks_round.add(self.path, {"line": "begun", "arm": "one", "life": 1})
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

    def test_the_code_and_its_numbers_are_in_its_print(self):
        before = weeks_round.fingerprint()
        self.assertEqual(before, weeks_round.fingerprint())
        nothing = lambda *_: None  # noqa: E731
        for where, name, value in [(weeks, "NICKS", ["Zed"] * 8), (weeks_run, "LOOP_TRIES", 4), (weeks_round, "GAIN", 1), (weeks_round, "ASKED", "x"),
                                   (api_.Api, "chat", nothing), (api_.Api, "seed_memories", nothing), (install.Install, "restart", nothing),
                                   (runner, "phase", api_.nonce_for), (weeks_round.Round, "gone", nothing), (rival, "events", api_.nonce_for),
                                   (weeks_exam, "CASES", weeks_exam.CASES[1:]), (weeks_run.Hatchling, "day_ends", lambda self: None),
                                   (rival, "MAX_TURNS", 3)]:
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
        weeks_round.add(self.path, {"line": "begun", "arm": "two", "life": 3})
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
        self.assertEqual(Round(self.path).gone(), [("one", 2, "its line broke off as it was written", 0)])
        # The next line is one of its own, and the life is lived again.
        Round(self.path).may_begin("one", 2, ARMS["one"], "c0")
        self.live("one", 2, 8)
        self.assertEqual((sorted(Round(self.path).ended["one"]), len(Round(self.path).gone())), ([1, 2], 1))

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
            weeks_round.give(Round(self.path), "all", whole.replace(rows[0], rows[0][:-1] + "x"))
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
        self.assertEqual(Round(path).given("all"), [bad, short, one, two, late])
        for again in (bad, one, late, one.replace("\n", "\r\n")):
            with self.assertRaises(NotARound):
                weeks_round.give(Round(path), "all", again)
        found = weeks_round.compare(Round(path))
        self.assertEqual(found["differ"], 0)
        text = weeks_round.report(Round(path), found)
        self.assertEqual(text.count("not counted: a reading of the whole"), 3)
        self.assertIn("the first that passed were given before it", text)
        self.assertIn(Round(path).hash, text)
        with self.assertRaises(NotARound):
            weeks_round.compare(Round(self.give("all", one)[0]))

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
        for third in (script(lines, only, mistakes=9), script(lines, only)):
            weeks_round.give(Round(path), "third", third)
        found = weeks_round.compare(Round(path))
        self.assertEqual((len(found["not_counted"]), found["rule"]["mean"]), (1, 0.5))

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
        self.round([7] * 12, [10] * 12)
        for lost, decides in ((3, True), (1, False)):
            for number in range(lost):
                with weeks_round.living(self.path, "one", number + 1):
                    raise weeks_run.Lost("gone")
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
        self.assertTrue(weeks_round.compare(Round(self.path))["result"].startswith("not shown"))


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


class Commands(OnFile):
    def setUp(self):
        super().setUp()
        with open(os.path.join(self.folder, "SHA256SUMS"), "w", encoding="utf-8") as file:
            file.write("00  a\n")
        for asked in (signal.SIGTERM, signal.SIGINT):
            self.addCleanup(signal.signal, asked, signal.getsignal(asked))
        patch = mock.patch.object(cli, "harness_commit", lambda: "c0")
        patch.start()
        self.addCleanup(patch.stop)

    def said(self, *args):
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
                  "--hosted", "openrouter", "--model", "a/m:free")
        self.assertIn("lives past 6 wait", self.refused("weeks", self.path, "--arm", "one", "--life", 7, "--release", self.folder))
        for number in range(1, 13):
            LOOKED.update({(q.text, q.key): q for q in weeks.life("r", number).questions})
        self.lived([7] * 6, [9] * 6)
        sheet = os.path.join(self.folder, "half.txt")
        self.assertEqual(self.said("weeks-sheet", self.path, "--half", "--out", sheet)[0], 0)
        for name, text in (("a", script(self.lines("half"))), ("b", script(self.lines("half"), back=True))):
            self.assertIn("it counts", self.said("weeks-read", self.path, self.file(name, text), "--half")[1])
        code, out = self.said("weeks-half", self.path)
        self.assertEqual((code, out), (0, "go on\n"))
        self.lived([7] * 12, [9] * 12, numbers=range(7, 13))
        lines = self.lines()
        first = next(id_ for id_, line in lines.items() if line.get("arm") == "one" and "noted, sorry" in line["answer"])
        third = os.path.join(self.folder, "third.txt")
        self.said("weeks-read", self.path, self.file("c", script(lines)))
        self.assertIn("there aren't two", self.refused("weeks-sheet", self.path, "--third", "--out", third))
        self.said("weeks-read", self.path, self.file("d", script(lines, but={first: "untrue"})))
        self.assertIn("a third reads", self.refused("weeks-compare", self.path))
        self.assertIn("62 lines", self.said("weeks-sheet", self.path, "--third", "--out", third)[1])
        only = weeks_round.readings(Round(self.path), "third")[1]
        self.said("weeks-read", self.path, "--third", self.file("e", script(lines, only)))
        code, out = self.said("weeks-compare", self.path)
        self.assertEqual(code, 0)
        self.assertIn("RESULT: better", out)
        self.assertIn("agreed on 99.7%", out)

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
            self.said("weeks-read", self.path, self.file(name, script(self.lines(), back=back)))
        self.assertIn("don't differ", self.said("weeks-sheet", self.path, "--third", "--out", self.path + "x")[1])
        self.assertIn("no third is needed", self.refused("weeks-read", self.path, "--third", self.file("c", script(self.lines(), set()))))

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
            with mock.patch.object(cli, "harness_commit", lambda: commit):
                self.assertIn("clean clone", self.refused("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", self.folder,
                                                          "--hosted", "openrouter", "--model", "m:free"))
                self.said("weeks-declare", f"{self.path}-{commit}", "--round", "r", "--lives", 2, "--one", "one", self.folder, "--standin")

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
            return lambda side, life, record, player, tell: record.update(TAKEN, answers=answered(life, right))
        self.assertEqual(self.install(play(14))[1], 1)
        # The agent takes plain http from this machine's own name alone.
        self.assertRegex(self.seen["endpoint"], r"^http://localhost:\d+/v1$")
        self.path += "x"
        self.standins()
        self.assertEqual(self.install(play(15))[1], 0)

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
        with open(self.path, encoding="utf-8") as file:
            self.assertNotIn(KEY, out + file.read())

    def test_a_life_is_shown(self):
        code, out = self.said("weeks-show", "--round", "x", "--life", "1")
        self.assertEqual((code, out.count("[week ")), (0, 21))
        self.assertEqual(out.count("\n  key: "), 15)


if __name__ == "__main__":
    unittest.main()
