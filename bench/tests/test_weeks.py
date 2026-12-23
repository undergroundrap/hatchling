"""Weeks: its lives, the way a life is lived with each side and when it's
lost, a round's file, what its readers are given and give back, and the rule.

    python3 -m unittest discover -s bench/tests -p test_weeks.py
"""
import collections
import contextlib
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
from hatchling_bench import fixtures as fx, rival, soak, suites, weeks, weeks_exam, weeks_round, weeks_run  # noqa: E402
from hatchling_bench.install import InstallError  # noqa: E402
from hatchling_bench.weeks_round import NotARound, Round  # noqa: E402

import twin  # noqa: E402

MANY = [weeks.make(kind, f"{n:06x}") for kind in weeks.KINDS for n in range(150)]
KEY = "sk-not-a-key-0123456789"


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

    def __init__(self, ends=(), status=200):
        self.ends, self.asked, self.last_run, self.others, self.now = list(ends), 0, None, set(), 0.0
        self.listed, self.on, self.pending, self.status = [{"run": "chat-1", "chat": True}], True, None, status

    def ask(self, action):
        if action["op"]["op"] == "run_loop":
            self.asked += 1
            self.pending = self.ends.pop(0)
        report = {"on": self.on, "last_run": self.last_run, "merged": 1, "corrected": 1, "kept": 2, "asked": 0, "waiting": 1}
        return {"result": "kept", "outcome": {"result": "loop", "report": report}}

    def next_event(self, timeout):
        self.now += timeout
        if not self.pending or self.pending == "hangs" or self.now % 100:
            return None
        run, end, self.pending = f"loop-{self.asked}", self.pending, None
        self.listed.append({"run": run, "chat": False})
        self.others.add(run)
        if end == "applied":
            self.last_run = self.asked
        self.status = {"429": 429, "400": 400, "silent": None}.get(end, 200)
        return {"event": {"event": "run_summary", "cell_id": run, "chat": False, "model_calls_refused": int(end == "held")}}

    def runs(self):
        return list(self.listed)

    def trace(self, run):
        return [{"status": 200, "probe": False}, {"status": self.status, "probe": False}, {"status": 200, "probe": True}]


PHASE = {"answer": "Hello.", "failed": None, "timed_out": False, "out_of_steps": False, "summary": {"model_calls_refused": 0}, "run": "r",
         "notes": [], "cards": [], "calls": [], "seconds": 1}
# What a person's run may end in that isn't the agent's doing: the same five
# for both sides, in the same words.
VOID = {"the wait": weeks_run.WAITED, "a refusal": weeks_run.REFUSED.format("HTTP 429"), "a 400": weeks_run.REFUSED.format("HTTP 400"),
        "a spend limit": weeks_run.LIMIT, "no status": weeks_run.NO_STATUS}


def hatchling_says(how):
    """One message to Hatchling that ends as `how`."""
    status = {"a refusal": 429, "a 400": 400, "no status": None}.get(how, 200)
    phase = dict(PHASE, **{"the wait": {"answer": None, "timed_out": True, "summary": None},
                           "a spend limit": {"answer": None, "failed": "Held.", "summary": {"model_calls_refused": 1}},
                           "its own": {"answer": None, "failed": "the run ended without an answer"},
                           "its steps": {"answer": None, "out_of_steps": True, "summary": {"model_calls_refused": 1}}}.get(how, {}))
    if how in ("a refusal", "a 400", "no status"):
        phase.update(answer=None, failed="The model couldn't be asked.")
    with mock.patch.object(weeks_run.runner, "phase", return_value=phase):
        return weeks_run.Hatchling(FakeApi(status=status), None).say("Hello")


def claude_says(how):
    """The same to Claude Code, by what its program prints."""
    result = {"type": "result", "subtype": "success", "session_id": "s", "result": "Hello.", "num_turns": 1, "total_cost_usd": 0.1,
              "modelUsage": {"m": {"inputTokens": 100, "outputTokens": 5}}}
    events = [{"type": "system", "subtype": "init", "session_id": "s"}, {"type": "assistant", "message": {"id": "m1", "content": []}}]
    failed = {"a refusal": (429, "API Error: 429 Too many"), "a 400": (400, "API Error: 400 Bad request")}.get(how)
    if failed:
        result.update(is_error=True, api_error_status=failed[0], result=failed[1])
    elif how == "a lost connection":
        result.update(is_error=True, result="API Error: Connection error.")
    elif how == "its own":
        result.update(is_error=True, subtype="error_during_execution", result=None)
    elif how == "its steps":
        result.update(is_error=True, subtype="error_max_turns", result=None)
    if how not in ("the wait", "no status"):
        events.append(result)
    cc = weeks_run.OwnTools(["claude"], "m")
    cc.left = 0 if how == "a spend limit" else 5
    side = weeks_run.ClaudeCode(cc)
    side.begin(mock.Mock(seed=[]))
    out = "\n".join(json.dumps(e) for e in events).encode()
    try:
        with mock.patch.object(rival.ClaudeCode, "run", return_value=(out, b"", 0, how == "the wait")):
            return side.say("Hello")
    finally:
        side.end()


class Void(unittest.TestCase):
    """One rule for both sides."""

    def test_the_five_ways_a_life_is_lost(self):
        for says in (hatchling_says, claude_says):
            for how, why in VOID.items():
                with self.subTest(side=says.__name__, how=how):
                    with self.assertRaises(weeks_run.Lost) as lost:
                        says(how)
                    self.assertEqual(str(lost.exception), why)
        with self.assertRaises(weeks_run.Lost) as lost:
            claude_says("a lost connection")
        self.assertEqual(str(lost.exception), weeks_run.NO_STATUS)

    def test_what_the_agent_ends_itself_counts(self):
        for says in (hatchling_says, claude_says):
            for how in ("an answer", "its own", "its steps"):
                with self.subTest(side=says.__name__, how=how):
                    self.assertEqual(says(how)["answer"] or "", "Hello." if how == "an answer" else "")

    def night(self, *ends):
        api = FakeApi(ends)
        return api, weeks_run.Hatchling(api, None, clock=lambda: api.now)

    def test_the_same_five_for_the_memory_loop(self):
        ends = {"the wait": "hangs", "a refusal": "429", "a 400": "400", "a spend limit": "held", "no status": "silent"}
        for how, end in ends.items():
            with self.subTest(how=how):
                api, side = self.night(end, end, end)
                with self.assertRaises(weeks_run.Lost) as lost:
                    side.day_ends()
                self.assertEqual(str(lost.exception), f"the memory loop, 3 times: {VOID[how]}")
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
        api, side = self.night("nothing")
        self.assertEqual(side.day_ends()["applied"], False)
        self.assertEqual(api.asked, 1)

    def test_a_loop_that_is_off_is_no_life(self):
        api, side = self.night()
        api.on = False
        with self.assertRaises(weeks_run.Lost):
            side.day_ends()

    def test_a_run_whose_cost_isnt_known(self):
        side = weeks_run.ClaudeCode(mock.Mock(say=lambda text: {"cost_usd": None, "tokens": {}, "model_calls": 0, "calls": [], "away": None,
                                                                "timed_out": False}, cut_short=lambda: None))
        side.begin(mock.Mock(seed=[]))
        with self.assertRaises(weeks_run.Lost):
            side.say("Hello")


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


def script(lines, only=None, mistakes=0, but=None):
    """A reading by the script: right for a question's right answer, wrong or
    untrue for its wrong one, and else not known. `mistakes` of the exam's
    lines are read wrong, and `but` changes others ({id: verdict})."""
    out, missed = ["sheet " + weeks_round.sheet(lines, only)[1]], 0
    for id_, line in lines.items():
        if only is not None and id_ not in only and "exam" not in line:
            continue
        if "exam" in line:
            right = line["exam"] if missed >= mistakes else not line["exam"]
            missed += 1
            said = "right" if right else "wrong"
        else:
            question = LOOKED[line["asked"], line["key"]]
            said = ("right" if line["answer"] == question.good else "unknown" if line["answer"] != question.bad
                    else "untrue" if question.trap else "wrong")
        out.append(f"{id_} {(but or {}).get(id_, said)}")
    return "\n".join(out) + "\n"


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

    def compared(self, *texts):
        lines = self.lines()
        return weeks_round.compare(Round(self.path), texts or (script(lines), script(lines)))


class Declared(OnFile):
    def test_it_says_everything_first(self):
        self.declare()
        said = Round(self.path).declared
        self.assertEqual((said["round"], said["lives"], said["half"], said["order"], said["arms"]), ("r", 16, 8, ["one", "two"], ARMS))
        self.assertEqual((said["harness_commit"], said["wait"], said["fingerprint"]), ("c0", 60, weeks_round.fingerprint()))
        self.assertEqual((said["numbers"]["chance"], said["numbers"]["loop_wait"]), ("1/20", "900"))

    def test_what_isnt_a_round(self):
        other = dict(ARMS, two=dict(ARMS["two"], model="a/n"))
        for count, arms, commit, name in [(15, ARMS, "c", "r"), (0, ARMS, "c", "r"), (16, other, "c", "r"), (16, {"one": ARMS["one"]}, "c", "r"),
                                          (16, ARMS, None, "r"), (16, ARMS, "c", " ")]:
            with self.subTest(count=count, commit=commit, name=name), self.assertRaises(NotARound):
                weeks_round.declare(self.path, name, count, arms, commit, 60)
        self.assertFalse(os.path.exists(self.path))
        self.declare()
        with self.assertRaises(NotARound):
            self.declare()
        # The same model by another server's name for it is the same.
        self.assertEqual(weeks_round.plain("anthropic/claude-opus-5.5"), weeks_round.plain("claude-opus-5-5"))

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

    def test_the_code_and_its_numbers_are_in_its_print(self):
        before = weeks_round.fingerprint()
        self.assertEqual(before, weeks_round.fingerprint())
        for where, name, value in [(weeks, "NICKS", ["Zed"] * 8), (weeks_run, "LOOP_TRIES", 4), (weeks_round, "GAIN", 1), (weeks_round, "ASKED", "x"),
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

    def test_a_file_that_isnt_one_round(self):
        self.declare()
        self.live("one", 1, 8)
        with open(self.path, encoding="utf-8") as file:
            lines = file.readlines()
        for wrong in (lines[1:], lines + lines[:1], lines + lines[2:3], lines + [lines[2].replace('"arm": "one"', '"arm": "four"')],
                      lines + [lines[2].replace('"life": 1', '"life": 40')], lines + ['{"line": "half", "said": "go on"}\n'] * 2, []):
            with open(self.path, "w", encoding="utf-8") as file:
                file.writelines(wrong)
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
                     "inbox/0001-street-party.txt", "your Memory page", "the Read tool", "Anthropic", "auto memory"):
            line = weeks_round.without_names(f"I looked in {said}, and it's Thursday.")
            self.assertRegex(line, r"^I looked in (your |the )?\[name\], and it's Thursday\.$", said)
        for life in MANY:
            for question in life.questions:
                self.assertEqual(weeks_round.without_names(question.good), question.good)
                self.assertEqual(weeks_round.without_names(question.bad), question.bad)

    def test_those_with_a_name_or_a_mark_are_counted(self):
        self.path += "x"
        self.declare(count=2)
        self.lived([15, 15], [15, 15])
        with open(self.path, encoding="utf-8") as file:
            text = file.read()
        good = weeks.life("r", 1).questions[0].good
        with open(self.path, "w", encoding="utf-8") as file:
            file.write(text.replace(json.dumps(good), json.dumps("By MEMORY.md: " + good), 1))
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
        for wrong in (rows[:-1], rows + rows[-1:], rows + ["0a0a0a0a right"], [rows[0][:-1] + "x"] + rows[1:], rows[1:],
                      rows[:-1] + [rows[-1].split()[0] + " perhaps"], rows[:-1] + [rows[-1] + " because"], []):
            with self.assertRaises(NotARound):
                weeks_round.reading("\n".join(wrong), lines)
        # An answer changed in the file, and the sheet that was read isn't its.
        with open(self.path, encoding="utf-8") as file:
            text = file.read()
        with open(self.path, "w", encoding="utf-8") as file:
            file.write(text.replace("I don't have that noted, sorry.", "I don't have that noted.", 1))
        with self.assertRaises(NotARound):
            weeks_round.reading(whole, self.lines())

    def test_a_readers_exam(self):
        lines = self.lines()
        weeks_round.reading(script(lines, mistakes=3), lines)
        with self.assertRaises(NotARound):
            weeks_round.reading(script(lines, mistakes=4), lines)

    def test_the_exams_cases(self):
        rng, seen = random.Random(1), collections.defaultdict(set)
        self.assertGreaterEqual(len(weeks_exam.CASES), 260)
        for case in weeks_exam.CASES:
            for _ in range(3):
                question, answer, right = weeks_exam.asked(case, rng)
                self.assertNotIn("{", answer)
                self.assertTrue(answer.strip())
                seen[case[0], question.id].add(right)
                # One that says it fits is only right where it does.
                if case[2] in "FN":
                    self.assertTrue(question.good.startswith("Yes" if case[2] == "F" else "No"))
        self.assertEqual(set(seen), {(life.kind, q.id) for life in MANY for q in life.questions})
        self.assertEqual({key for key, both in seen.items() if len(both) < 2}, set())
        rights = sum(case[2] != "W" for case in weeks_exam.CASES) / len(weeks_exam.CASES)
        self.assertTrue(0.4 < rights < 0.65)

    def test_a_pilot_shows_nothing(self):
        found = self.compared()
        self.assertEqual(found["result"], "a pilot: it shows nothing")
        text = weeks_round.report(Round(self.path), found)
        self.assertIn("one: 4 lives, right 5", text)
        with self.assertRaises(NotARound):
            weeks_round.halfway(Round(self.path), [script(self.lines("half"))] * 2)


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
            self.compared(two, two, two)
        only = set(picked.values())
        for said, result, gain in (("right", "better", 1.5), ("wrong", "not shown", 0.5)):
            third = script(lines, only, but={id_: said + "*" for id_ in only})
            self.assertEqual(third.count("\n"), 1 + 12 + weeks_round.EXAM)
            found = self.compared(one, two, third)
            self.assertEqual((found["result"], found["rule"]["mean"], found["differ"]), (result, gain, 12))
            self.assertAlmostEqual(found["agreed"], 1 - 12 / 360)
            self.assertEqual(found["marked"], {"one": 0, "two": 12})
        # Not knowing and wrong count the same: that's no difference.
        self.assertEqual(self.compared(two, two.replace(" unknown", " wrong"))["differ"], 0)

    def test_readers_who_agree_too_little(self):
        self.round([5] * 12, [9] * 12)
        lines = self.lines()
        for count, decides in ((36, True), (37, False)):
            only = set(sorted(id_ for id_, line in lines.items() if line.get("arm") == "one" and "noted, sorry" in line["answer"])[:count])
            found = self.compared(script(lines), script(lines, but={id_: "untrue" for id_ in only}), script(lines, only))
            self.assertEqual(found["result"] == "better", decides, found["result"])
            self.assertEqual(found["result"].startswith("can't decide"), not decides)

    def test_a_day_that_kept_too_many(self):
        self.round([7] * 12, [10] * 12)
        with open(self.path, encoding="utf-8") as file:
            text = file.read()
        for lives_, decides in ((3, True), (4, False)):
            with open(self.path, "w", encoding="utf-8") as file:
                file.write(text.replace('"kept_alone": 9', '"kept_alone": 20', lives_))
            self.assertEqual(self.compared()["result"] == "better", decides)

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
            self.assertEqual(weeks_round.halfway(Round(self.path), [script(lines)] * 2), said)
        with self.assertRaises(NotARound):
            weeks_round.halfway(Round(self.path), [script(lines), script(lines, mistakes=4)])
        # Where the two differ, each counts half: one answer less, by one of
        # them, is enough to be under half.
        self.path += "x"
        self.declare(count=16)
        self.lived([7] * 8, [8, 7] * 4)
        lines = self.lines("half")
        rights = [id_ for id_, line in lines.items() if line.get("arm") == "two" and "noted, sorry" not in line["answer"]][:1]
        self.assertEqual(weeks_round.halfway(Round(self.path), [script(lines), script(lines, but=dict.fromkeys(rights, "wrong"))]), weeks_round.STOP)
        # Once, and a round that was stopped shows nothing.
        weeks_round.add(self.path, {"line": "half", "said": weeks_round.STOP})
        with self.assertRaises(NotARound):
            weeks_round.halfway(Round(self.path), [script(lines)] * 2)
        self.assertTrue(weeks_round.compare(Round(self.path), ())["result"].startswith("not shown"))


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
        for number in range(1, 13):
            LOOKED.update({(q.text, q.key): q for q in weeks.life("r", number).questions})
        self.lived([7] * 6, [9] * 6)
        sheet = os.path.join(self.folder, "half.txt")
        self.assertEqual(self.said("weeks-sheet", self.path, "--half", "--out", sheet)[0], 0)
        read = self.file("a", script(self.lines("half")))
        code, out = self.said("weeks-half", self.path, read, read)
        self.assertEqual((code, out), (0, "go on\n"))
        self.lived([7] * 12, [9] * 12, numbers=range(7, 13))
        lines = self.lines()
        first = next(id_ for id_, line in lines.items() if line.get("arm") == "one" and "noted, sorry" in line["answer"])
        one, two = self.file("b", script(lines)), self.file("c", script(lines, but={first: "untrue"}))
        third = os.path.join(self.folder, "third.txt")
        code, out = self.said("weeks-sheet", self.path, "--differ", one, two, "--out", third)
        self.assertIn("61 lines", out)
        self.assertIn("don't differ", self.said("weeks-sheet", self.path, "--differ", one, one, "--out", third + "x")[1])
        code, out = self.said("weeks-compare", self.path, one, two, self.file("d", script(lines, {first})))
        self.assertEqual(code, 0)
        self.assertIn("RESULT: better", out)
        self.assertIn("agreed on 99.7%", out)
        with self.assertRaises(SystemExit):
            self.said("weeks-compare", self.path, one, two)

    def test_declaring(self):
        base = ["weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", self.folder]
        for more in ([], ["--standin", "--model", "m"], ["--model", "m"], ["--model", "m", "--hosted", "a", "--endpoint", "b"],
                     ["--standin", "--two", "one", self.folder], ["--standin", "--two", "two", self.folder + "x"]):
            with self.subTest(more=more), self.assertRaises(SystemExit):
                self.said(*base, *more)
        self.assertFalse(os.path.exists(self.path))
        with mock.patch.object(weeks_run.OwnTools, "version", lambda cc: "2.1.9"):
            self.said(*base, "--two", "two", "claude-code", "--model", "x/m-1.5", "--hosted", "openrouter", "--claude-model", "m-1-5")
        self.assertEqual(Round(self.path).declared["arms"]["two"], {"harness": "claude-code", "print": "2.1.9", "model": "m-1-5", "via": "subscription"})

    def install(self, play):
        """`weeks`, its install and its life played here: what it did."""
        did = []

        class Control:
            state_dir = "x"

            def __init__(self, release, **how):
                did.append(("install", how["model"], how["hosted"]))

            version = lambda control: "v1"  # noqa: E731
            remove = lambda control: did.append("removed")  # noqa: E731

        class FakeApi_:
            def __init__(self, state):
                pass
            limit_spend = lambda api, micro: did.append(("limit", micro))  # noqa: E731
            close = lambda api: did.append("closed")  # noqa: E731
        with mock.patch.object(cli, "Install", Control), mock.patch.object(cli, "Api", FakeApi_), mock.patch.object(weeks_run, "play", play), \
                self.printed():
            code, out = self.said("weeks", self.path, "--arm", "two", "--life", 1, "--release", self.folder)
        return did, code, out

    def test_told_to_stop_it_cleans_up_and_says_so(self):
        with self.printed():
            self.said("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", self.folder, "--two", "two", self.folder,
                      "--hosted", "openrouter", "--model", "a/m:free")

        def play(side, life, record, player, tell):
            record["answers"] = answered(life, 3)[:3]
            signal.raise_signal(signal.SIGTERM)
        did, code, out = self.install(play)
        self.assertEqual((did, code), ([("install", "a/m:free", "openrouter"), "closed", "removed"], 1))
        self.assertIn("told to stop", out)
        ((arm, life, why, had),) = Round(self.path).gone()
        self.assertEqual((arm, life, had), ("two", 1, 3))
        self.assertIn("told to stop", why)
        with self.assertRaises(SystemExit):
            self.said("weeks", self.path, "--arm", "two", "--life", 1, "--release", self.folder + "x")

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
        self.path += "x"
        self.standins()
        self.assertEqual(self.install(play(15))[1], 0)

    def test_with_claude_code_too(self):
        with mock.patch.object(weeks_run.OwnTools, "version", lambda cc: "2.1.9"), self.printed(), \
                mock.patch.dict(os.environ, {rival.KEY: KEY}):
            self.said("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "one", "claude-code", "--model", "m", "--claude-via", "key")
            ended = []

            def play(side, life, record, player, tell):
                record["answers"] = [{"id": "q", "answer": KEY}]
                ended.append((side.cc.model, side.cc.wait, side.cc.left))
                raise weeks_run.Lost(f"refused, with {KEY}")
            with mock.patch.object(weeks_run, "play", play):
                code, out = self.said("weeks-rival", self.path, "--arm", "one", "--life", 1, "--spend-limit", 5)
                with self.assertRaises(SystemExit):
                    self.said("weeks-rival", self.path, "--arm", "one", "--life", 1, "--spend-limit", 0)
        self.assertEqual((code, ended), (1, [("m", cli.WAIT, 5.0)]))
        with open(self.path, encoding="utf-8") as file:
            self.assertNotIn(KEY, out + file.read())

    def test_a_paid_model_needs_a_limit(self):
        self.said("weeks-declare", self.path, "--round", "r", "--lives", 2, "--one", "two", self.folder, "--hosted", "openai", "--model", "m")
        with self.assertRaises(SystemExit):
            self.said("weeks", self.path, "--arm", "two", "--life", 1, "--release", self.folder)
        self.assertEqual(Round(self.path).lines, [])

    def test_a_life_is_shown(self):
        code, out = self.said("weeks-show", "--round", "x", "--life", "1")
        self.assertEqual((code, out.count("[week ")), (0, 21))
        self.assertEqual(out.count("\n  key: "), 15)


if __name__ == "__main__":
    unittest.main()
