"""The soak's judge (WO-072): what keeps growing fails, naming itself, and
what levels off, or only wobbles, passes."""
import math
import os
import random
import shutil
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from hatchling_bench import soak  # noqa: E402

MIB = 1 << 20


def run(shape, rounds=40, per=50):
    """Samples of one measure, `memory`, after each round of `per`
    operations, its value `shape(ops)`."""
    return [(n * per, {"memory": shape(n * per)}) for n in range(1, rounds + 1)]


RULES = {"memory": soak.Rule("bytes", floor=4 * MIB)}


class Judge(unittest.TestCase):
    def test_a_steady_leak_fails_naming_what_grew_and_by_how_much(self):
        broken = soak.judge(run(lambda ops: 50 * MIB + ops * 64 * 1024), RULES)
        self.assertEqual([measure for measure, _ in broken], ["memory"])
        why = broken[0][1]
        self.assertIn("kept growing", why)
        self.assertIn("31.2 MiB in the last quarter", why)
        self.assertIn("62.5 MiB per 1000 operations", why)

    def test_a_leak_that_starts_late_fails(self):
        broken = soak.judge(run(lambda ops: 50 * MIB + max(0, ops - 1000) * 64 * 1024), RULES)
        self.assertEqual([measure for measure, _ in broken], ["memory"])

    def test_a_measure_that_shrank_early_and_then_grows_fails(self):
        # A store compacted early on, then leaking: its early growth is
        # negative, which mustn't excuse any growth late.
        shape = lambda ops: 90 * MIB - ops * 64 * 1024 if ops < 600 else 52.5 * MIB + (ops - 600) * 32 * 1024
        self.assertEqual([measure for measure, _ in soak.judge(run(shape), RULES)], ["memory"])

    def test_growth_that_levels_off_passes(self):
        self.assertEqual(soak.judge(run(lambda ops: 50 * MIB + 40 * MIB * (1 - math.exp(-ops / 300))), RULES), [])
        self.assertEqual(soak.judge(run(lambda ops: 50 * MIB + 2 * MIB * math.log(ops)), RULES), [])
        self.assertEqual(soak.judge(run(lambda ops: 50 * MIB + 200 * MIB * min(ops, 400) / 400), RULES), [])

    def test_a_leak_after_much_early_growth_still_fails(self):
        # A cache warming up early doesn't excuse a leak late.
        shape = lambda ops: 50 * MIB + 60 * MIB * (1 - math.exp(-ops / 200)) + ops * 12 * 1024
        self.assertEqual([measure for measure, _ in soak.judge(run(shape), RULES)], ["memory"])

    def test_a_run_of_any_length_is_held_to_the_same_floor(self):
        for rounds in (20, 40, 160):
            leak = soak.judge(run(lambda ops: 50 * MIB + ops * 6 * 1024, rounds=rounds), RULES)
            self.assertEqual([measure for measure, _ in leak], ["memory"], rounds)
            self.assertEqual(soak.judge(run(lambda ops: 50 * MIB + ops * 2 * 1024, rounds=rounds), RULES), [], rounds)

    def test_a_leak_emptied_by_restarts_early_is_caught_after_them(self):
        restarts = (500, 1000, 1500)  # in the first third of 80 rounds
        shape = lambda ops: 20 * MIB + (ops - max([0] + [r for r in restarts if r <= ops])) * 16 * 1024
        self.assertEqual([measure for measure, _ in soak.judge(run(shape, rounds=80), RULES)], ["memory"])

    def test_a_flat_measure_with_noise_passes(self):
        noise = random.Random(7)
        self.assertEqual(soak.judge(run(lambda ops: 50 * MIB + noise.uniform(-3, 3) * MIB), RULES), [])

    def test_one_wild_sample_moves_nothing(self):
        samples = run(lambda ops: 50 * MIB)
        samples[-1][1]["memory"] = 500 * MIB
        self.assertEqual(soak.judge(samples, RULES), [])

    def test_growth_under_its_floor_passes(self):
        self.assertEqual(soak.judge(run(lambda ops: 50 * MIB + ops * 1024), RULES), [])

    def test_a_sample_over_its_limit_fails_even_if_flat(self):
        rules = {"processes": soak.Rule("count", floor=2, most=40)}
        samples = [(n * 50, {"processes": 12}) for n in range(1, 41)]
        self.assertEqual(soak.judge(samples, rules), [])
        samples[20][1]["processes"] = 41
        self.assertEqual(soak.judge(samples, rules), [("processes", "41 after 1050 operations, over its limit of 40")])

    def test_too_few_samples_is_said_not_passed(self):
        self.assertEqual(soak.judge(run(lambda ops: 0, rounds=5), RULES), [("memory", "too few samples to judge it")])
        self.assertEqual(soak.judge(run(lambda ops: 0), {"files": soak.Rule("count", floor=8)}),
                         [("files", "too few samples to judge it")])

    def test_each_measure_is_judged_on_its_own(self):
        samples = [(n * 50, {"memory": 50 * MIB, "files": 20 + n}) for n in range(1, 41)]
        rules = dict(RULES, files=soak.Rule("count", floor=4))
        self.assertEqual([measure for measure, _ in soak.judge(samples, rules)], ["files"])


    def test_growth_it_may_make_is_not_judged_and_more_is(self):
        rules = {"memory": soak.Rule("bytes", floor=MIB, allowed=8 * MIB)}
        self.assertEqual(soak.judge(run(lambda ops: ops * 8 * 1024), rules), [])
        self.assertEqual(soak.judge(run(lambda ops: ops * 4 * 1024), rules), [])
        broken = soak.judge(run(lambda ops: ops * 12 * 1024), rules)
        self.assertEqual([measure for measure, _ in broken], ["memory"])
        self.assertIn("3.7 MiB per 1000 operations beyond the 8.0 MiB it may, over its floor of 1.0 MiB",
                      broken[0][1])


class Rates(unittest.TestCase):
    def test_a_counter_is_made_what_it_climbed_per_1000_operations(self):
        samples = [(100, {"cpu": 2.0, "memory": 5}), (300, {"cpu": 3.0, "memory": 6}), (400, {"cpu": 4.5, "memory": 7})]
        self.assertEqual(soak.rates(samples, ["cpu"]), [(300, {"cpu": 5.0, "memory": 6}), (400, {"cpu": 15.0, "memory": 7})])

    def test_a_counter_that_fell_is_left_out_of_that_round(self):
        # Restarted, or a thread ended: what it climbed that round isn't known.
        samples = [(100, {"cpu": 9.0, "memory": 1}), (200, {"cpu": 1.5, "memory": 2}), (300, {"cpu": 2.0})]
        self.assertEqual(soak.rates(samples, ["cpu"]), [(200, {"memory": 2}), (300, {"cpu": 5.0})])

    def test_a_counter_missing_from_either_side_is_left_out(self):
        samples = [(100, {}), (200, {"cpu": 1.0}), (300, {"cpu": 2.0})]
        self.assertEqual(soak.rates(samples, ["cpu"]), [(200, {}), (300, {"cpu": 10.0})])

    def test_work_that_slows_as_data_builds_up_fails_and_steady_work_passes(self):
        rules = {"cpu": soak.Rule("seconds", floor=0.5)}
        steady = [(n * 50, {"cpu": n * 0.4}) for n in range(1, 42)]
        self.assertEqual(soak.judge(soak.rates(steady, ["cpu"]), rules), [])
        slowing = [(n * 50, {"cpu": n * n * 0.01}) for n in range(1, 42)]
        self.assertEqual([m for m, _ in soak.judge(soak.rates(slowing, ["cpu"]), rules)], ["cpu"])


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as file:
        file.write(text)


def pretend_process(proc, pid, threads, files, switches):
    """A process whose first thread switched `switches` + 1 times, and each
    other thread 3 times: its own status says only the first's."""
    base = os.path.join(proc, str(pid))
    first = f"Name:\tx\nThreads:\t{threads}\nvoluntary_ctxt_switches:\t{switches}\nnonvoluntary_ctxt_switches:\t1\n"
    write(os.path.join(base, "status"), first)
    write(os.path.join(base, "task", str(pid), "status"), first)
    for n in range(1, threads):
        write(os.path.join(base, "task", f"{pid}{n}", "status"),
              "Name:\tx\nvoluntary_ctxt_switches:\t2\nnonvoluntary_ctxt_switches:\t1\n")
    os.makedirs(os.path.join(base, "fd"))
    for n in range(files):
        write(os.path.join(base, "fd", str(n)), "")


@unittest.skipUnless(sys.platform.startswith("linux"), "reads Linux's /proc and cgroup layout")
class Sampler(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp()
        self.proc = os.path.join(self.root, "proc")
        self.cgroup = os.path.join(self.root, "cgroup")

    def tearDown(self):
        shutil.rmtree(self.root)

    def test_a_unit_is_measured_with_every_process_in_the_groups_under_it(self):
        unit = os.path.join(self.cgroup, "system.slice", "hatchling.service")
        write(os.path.join(unit, "memory.current"), "99999999\n")  # cache included: not read
        write(os.path.join(unit, "memory.stat"), "anon 73400320\nfile 26599679\nkernel 1\n")
        write(os.path.join(unit, "cpu.stat"), "usage_usec 5000000\nuser_usec 4000000\nsystem_usec 1000000\n")
        write(os.path.join(unit, "broker", "cgroup.procs"), "10\n")
        write(os.path.join(unit, "cells", "one", "cgroup.procs"), "11\n12\n")
        write(os.path.join(unit, "cgroup.procs"), "")
        pretend_process(self.proc, 10, threads=6, files=9, switches=40)
        pretend_process(self.proc, 11, threads=1, files=4, switches=5)
        # 12 ended between being listed and being read, and one of 10's
        # threads between its task being listed and read.
        os.makedirs(os.path.join(self.proc, "10", "task", "1099"))
        self.assertEqual(soak.of_unit("broker", "/system.slice/hatchling.service", self.proc, self.cgroup), {
            "broker memory": 73400320, "broker processes": 2, "broker threads": 7, "broker open files": 13,
            "broker cpu": 5.0, "broker switches": 41 + 5 * 3 + 6})

    def test_a_unit_not_running_has_no_memory_and_no_processes(self):
        self.assertEqual(soak.of_unit("host", "/system.slice/gone.service", self.proc, self.cgroup), {
            "host processes": 0, "host threads": 0, "host open files": 0, "host switches": 0})
        self.assertEqual(soak.down({"host": "/g", "broker": "/b"}, {"broker memory": 1, "host processes": 0}), ["host"])

    def test_disk_is_what_each_entry_holds_not_what_a_link_points_at(self):
        state = os.path.join(self.root, "state")
        write(os.path.join(state, "conversations", "a", "one.json"), "x" * 10000)
        write(os.path.join(state, "memory.db"), "y" * 5000)
        outside = os.path.join(self.root, "big")
        write(outside, "z" * 1000000)
        os.symlink(outside, os.path.join(state, "conversations", "link"))
        held = soak.on_disk(state)
        self.assertEqual(sorted(held), ["disk conversations", "disk memory.db"])
        self.assertGreaterEqual(held["disk conversations"], 10000)
        self.assertLess(held["disk conversations"], 100000)
        self.assertGreaterEqual(held["disk memory.db"], 4096)

    def test_an_entry_gone_since_it_was_listed_is_left_out(self):
        state = os.path.join(self.root, "state")
        write(os.path.join(state, "kept"), "x")
        listed = os.listdir
        with mock.patch.object(soak.os, "listdir", lambda path: listed(path) + ["gone"] if path == state else listed(path)):
            self.assertEqual(sorted(soak.on_disk(state)), ["disk kept"])

    def test_a_disk_mounted_inside_an_entry_is_counted_as_what_it_has_in_use(self):
        state = os.path.join(self.root, "state")
        write(os.path.join(state, "room", "disk.img"), "x" * 5000)
        os.makedirs(os.path.join(state, "room", "mnt"))
        mounted = os.path.join(state, "room", "mnt")
        with mock.patch.object(soak.os.path, "ismount", lambda path: path == mounted), \
                mock.patch.object(soak, "in_use", lambda path: 7 << 20 if path == mounted else None):
            held = soak.on_disk(state)
        self.assertEqual(held["disk room inside"], 7 << 20)
        self.assertLess(held["disk room"], 1 << 20)


class PretendApi:
    def __init__(self, trial):
        self.trial = trial
        self.welcome = {"type": "welcome", "grants": [{"grant": "egress", "destination": "x"},
                                                      {"grant": "channel-send", "channel": "local"}]}
        self.schedules = {}
        self.resolves = []

    def new_conversation(self):
        self.trial.conversations += 1

    def library(self):
        return {"result": "library", "files": [{"id": f"f{n}"} for n in self.trial.library]}

    def ask(self, action):
        if action["action"] == "remove_library_file":
            self.trial.library.remove(int(action["id"][1:]))
            return {"result": "library_file_removed", "id": action["id"]}
        op = action["op"]
        if op["op"] == "create":
            assert op["grants"] == self.welcome["grants"] and op["channel"] == "local"
            made = f"s{len(self.schedules) + 1}"
            self.schedules[made] = op["when"]
            return {"outcome": {"result": "created", "id": made}}
        if op["op"] == "resolve":
            # Held a moment after the service is back, not at once.
            self.resolves.append(op["id"])
            return {"outcome": {"result": "resolved" if len(self.resolves) % 2 == 0 else "not_found"}}
        del self.schedules[op["id"]]
        self.trial.cancelled.append(op["id"])
        return {"outcome": {"result": "cancelled"}}

    def forget_memories(self):
        forgotten, self.trial.memories = len(self.trial.memories), []
        return forgotten


class PretendTrial:
    """An install as the soak drives it, in memory. `leak` is a file in its
    state that a chat adds to and nothing takes from."""

    def __init__(self, state_dir, leak=False, breaks_at=None):
        self.api = PretendApi(self)
        self.standin = mock.Mock(watched=3, watch=None)
        self.control = mock.Mock(state_dir=state_dir)
        self.leak, self.breaks_at = leak, breaks_at
        self.said, self.conversations, self.restarts, self.memories = 0, 0, 0, []
        self.library = []
        self.cancelled = []
        self.told = ""

    def say(self, text, *moves):
        self.said += 1
        if self.said == self.breaks_at:
            raise soak.Broken(f"no answer to {text!r}: it took too long")
        self.told = "the model was sent: " + text
        came = {"calls": []}
        for move in moves:
            made = move(None)
            for name, args in made.get("calls", []):
                output = args["command"][-1].split("echo ")[1].split()[0] if name == "run" else "ok"
                if name == "memory_propose":
                    self.memories.append(args["content"])
                if name == "give_file":
                    self.library.append(int(args["path"].split("-")[1].split(".")[0]))
                came["calls"].append({"name": name, "status": "ok", "output": output})
        if self.leak and text.startswith("Soak chat"):
            with open(os.path.join(self.control.state_dir, "leak"), "a", encoding="utf-8") as file:
                file.write("x" * 2000000)
        return came

    def used(self, came, tool):
        [made] = [c for c in came["calls"] if c["name"] == tool]
        return made["output"]

    def restart(self):
        self.restarts += 1


class Run(unittest.TestCase):
    def setUp(self):
        self.state = tempfile.mkdtemp()
        with open(os.path.join(self.state, "kept"), "w", encoding="utf-8") as file:
            file.write("kept\n")
        self.said = []

    def tearDown(self):
        shutil.rmtree(self.state)

    def soak(self, trial, rounds=12, idle=0, wait=None):
        with mock.patch.object(soak, "on_disk", lambda root: {f"disk {name}": os.path.getsize(os.path.join(root, name))
                                                               for name in os.listdir(root)}):
            return soak.soak(trial, {}, rounds, idle, self.said.append, wait or (lambda seconds: None))

    def test_a_clean_run_passes_and_counts_each_kind_of_operation(self):
        trial = PretendTrial(self.state)
        record = self.soak(trial)
        self.assertEqual((record["stopped"], record["broken"]), (None, []))
        self.assertEqual(record["operations"], {"chat": 36, "go on": 36, "command": 24, "handover": 12,
                                                "remember": 12, "schedule": 13, "cancel": 12, "forget": 2,
                                                "tidy": 2})
        self.assertEqual(len(record["samples"]), 13)
        self.assertEqual(record["samples"][-1][0], 149)
        # The every-minute schedule is still there; each other was cancelled.
        self.assertEqual(list(trial.api.schedules.values()), [soak.EVERY_MINUTE])
        # Each round numbers 11 things (one schedule before them all), and
        # the 10th round's forgetting leaves only the 11th's and 12th's facts.
        self.assertEqual((trial.conversations, trial.restarts), (36, 0))
        self.assertEqual(trial.memories, [f"Soak fact {n}: the owner's number {n} is theirs." for n in (121, 132)])
        # The 10th round's tidying leaves only the 11th's and 12th's files,
        # each in its slot: the agent's computer keeps no file per hand-over.
        self.assertEqual(trial.library, [120 % soak.SLOTS, 131 % soak.SLOTS])
        self.assertEqual(self.said, ["round 10 of 12: 125 operations, 0s"])
        # What the model was sent is the latest new conversation's: the 12th
        # round's third, not the message after it.
        self.assertEqual(record["samples"][-1][1]["prompt bytes"],
                         len("the model was sent: Soak chat 126: how is it going?"))
        self.assertNotIn("prompt bytes", record["samples"][0][1])

    def test_the_service_is_restarted_only_in_the_first_third(self):
        trial = PretendTrial(self.state)
        record = self.soak(trial, rounds=60)
        # 12 operations a round, 2 more every 5th, and the schedule before.
        self.assertEqual((trial.restarts, record["restarted"]), (2, [126, 251]))
        # The schedule each restart holds is let go on, asked for till it is.
        self.assertEqual(trial.api.resolves, ["s1"] * 4)
        self.assertIn("restarted 2 times, the last after 251 operations", soak.report(record))

    def test_the_every_minute_schedule_is_cancelled_before_the_idle_stretch(self):
        trial = PretendTrial(self.state)
        waited = []
        with mock.patch.object(soak, "idle", lambda units, minutes, wait: waited.append(list(trial.cancelled)) or {}):
            record = self.soak(trial, idle=5)
        self.assertEqual(record["stopped"], None)
        self.assertEqual(trial.api.schedules, {})
        self.assertEqual(waited[0][-1], "s1", "the every-minute schedule, cancelled before")

    def test_a_schedule_whose_runs_never_reach_the_model_fails_the_soak(self):
        self.assertEqual([soak.too_few(*case) for case in [(0, 119), (1, 120), (30, 3600), (31, 3600)]], [None] * 4)
        self.assertEqual(soak.too_few(29, 3600),
                         "the schedule due every minute asked the model 29 times in 3600s, fewer than 30")
        asked = []
        with mock.patch.object(soak, "too_few", lambda ran, seconds: asked.append(ran) or "it never ran"):
            trial = PretendTrial(self.state)
            record = self.soak(trial, rounds=5)
        self.assertEqual((asked, trial.standin.watch), ([3], "Soak schedule"))
        self.assertEqual((record["stopped"], record["scheduled"]), ("it never ran", 3))
        self.assertIn("its schedule's runs asked the model 3 times", soak.report(record))

    def test_a_disk_entry_made_during_the_run_held_nothing_before(self):
        samples = [(1, {"disk a": 5}), (2, {"disk a": 5, "disk b": 9, "memory": 3})]
        self.assertEqual(soak.filled(samples), [(1, {"disk a": 5, "disk b": 0}),
                                                (2, {"disk a": 5, "disk b": 9, "memory": 3})])

    def test_a_run_told_to_end_stops_and_keeps_its_record(self):
        trial = PretendTrial(self.state)
        say = trial.say
        def ending(text, *moves):
            if trial.said == 40:  # round 5's first message
                raise soak.Ended("the time allowed ran out")
            return say(text, *moves)
        trial.say = ending
        record = self.soak(trial)
        self.assertEqual(record["stopped"], "after 49 operations, in round 5: the time allowed ran out")

    def test_a_store_that_grows_with_every_chat_fails_naming_itself(self):
        record = self.soak(PretendTrial(self.state, leak=True))
        self.assertEqual([measure for measure, _ in record["broken"]], ["disk leak"])
        self.assertIn("kept growing", record["broken"][0][1])

    def test_growth_already_known_is_reported_under_its_issue_and_fails_nothing(self):
        with mock.patch.dict(soak.KNOWN, {"disk leak": 7, "disk kept": 8}):
            record = self.soak(PretendTrial(self.state, leak=True))
        self.assertEqual(record["broken"], [])
        [held, (leak, issue, why)] = record["known"]
        self.assertEqual((leak, issue), ("disk leak", 7))
        self.assertIn("kept growing", why)
        self.assertEqual(held, ("disk kept", 8, None))
        lines = soak.report(record)
        self.assertIn(f"KNOWN #7 disk leak: {why}", lines)
        self.assertIn("HELD #8 disk kept: it no longer grows, so its entry in KNOWN can go", lines)
        self.assertEqual(lines[-1], "nothing else kept growing")

    def test_the_rules_set_from_the_first_run_judge_disk_exactly(self):
        rule = soak.rule_for("disk conversation")
        self.assertEqual((rule.floor, rule.allowed, rule.known), (128 << 10, 0, None))
        self.assertEqual(soak.rule_for("disk schedules").allowed, 1 << 20)
        log = soak.rule_for("disk schedules.activity")
        self.assertEqual((log.allowed, log.most, log.known), (4 << 20, 32 << 20, None))
        self.assertEqual(soak.rule_for("disk vault").most, 33 << 20)
        self.assertEqual(soak.KNOWN, {})

    def test_the_trace_store_may_fill_with_the_schedules_runs_and_no_more(self):
        trace = "disk schedules.trace"
        rules = {trace: soak.rule_for(trace)}
        # As CI's first soak whose schedule ran: KiB after so many operations.
        seen = [(1, 8), (126, 180), (251, 288), (376, 444), (501, 548), (626, 708), (750, 1348), (874, 1452),
                (998, 1616), (1122, 1720), (1246, 1876), (1370, 1980), (1494, 2084), (1618, 2252), (1742, 2356), (1866, 2516)]
        self.assertEqual(soak.judge([(ops, {trace: kib << 10}) for ops, kib in seen], rules), [])
        # The chats' runs kept too: full at 200 runs early on, then level.
        full = [(ops, {trace: (kib + min(40 * ops, 10 << 10)) << 10}) for ops, kib in seen]
        [(measure, why)] = soak.judge(full, rules)
        self.assertEqual(measure, trace)
        self.assertIn("over its limit of 8.0 MiB", why)
        # Removed runs whose files stay, a little for each operation.
        [(_, why)] = soak.judge([(ops, {trace: (kib + 2.5 * ops) * 1024}) for ops, kib in seen], rules)
        self.assertIn("kept growing", why)

    def test_an_audit_log_is_measured_with_its_older_copy(self):
        moved = {"disk schedules.activity": 100, "disk schedules.activity.1": 16 << 20, "disk vault": 5}
        self.assertEqual(soak.with_older_copies(moved), {"disk schedules.activity": (16 << 20) + 100, "disk vault": 5})
        self.assertEqual(soak.with_older_copies({"disk vault": 5}), {"disk vault": 5})

    def test_the_run_measures_the_activity_log_with_its_older_copy(self):
        for name, size in (("schedules.activity", 300), ("schedules.activity.1", 700)):
            with open(os.path.join(self.state, name), "w", encoding="utf-8") as file:
                file.write("x" * size)
        last = self.soak(PretendTrial(self.state))["samples"][-1][1]
        self.assertEqual(last["disk schedules.activity"], 1000)
        self.assertNotIn("disk schedules.activity.1", last)

    def test_an_audit_log_past_its_bound_fails(self):
        rules = {"disk schedules.activity": soak.rule_for("disk schedules.activity")}
        # 2.5 MiB per 1000 operations, as in CI: within what it may grow.
        held = [(n * 50, {"disk schedules.activity": n * 128 << 10}) for n in range(1, 41)]
        self.assertEqual(soak.judge(held, rules), [])
        # The same, from a log already near its bound, and past it.
        past = [(ops, {"disk schedules.activity": (28 << 20) + value["disk schedules.activity"]}) for ops, value in held]
        self.assertEqual(soak.judge(past, rules), [("disk schedules.activity",
                                                    "33.0 MiB after 2000 operations, over its limit of 32.0 MiB")])

    def test_an_install_that_stops_answering_stops_the_run_and_says_where(self):
        # Ten messages a round: the 31st is round 4's first.
        record = self.soak(PretendTrial(self.state, breaks_at=31))
        self.assertEqual(record["stopped"], "after 37 operations, in round 4: no answer to "
                                            "'Soak chat 35: how is it going?': it took too long")
        self.assertEqual(record["broken"], [])
        self.assertEqual(len(record["samples"]), 4)

    def test_an_api_that_stops_answering_or_a_restart_that_fails_stops_the_run_too(self):
        trial = PretendTrial(self.state)
        trial.restart = mock.Mock(side_effect=soak.InstallError("the service didn't come back"))
        record = self.soak(trial, rounds=30)
        self.assertEqual(record["stopped"], "after 125 operations, in round 10: the service didn't come back")
        trial = PretendTrial(self.state)
        trial.api.ask = mock.Mock(side_effect=soak.ApiError("no answer to manage_schedule within 60s"))
        record = self.soak(trial)
        self.assertEqual(record["stopped"], "before the first round: no answer to manage_schedule within 60s")
        self.assertEqual((len(record["samples"]), trial.said), (1, 0))
        # Or partway through a round.
        trial = PretendTrial(self.state)
        trial.api.forget_memories = mock.Mock(side_effect=soak.ApiError("no answer to forget_memories within 60s"))
        record = self.soak(trial)
        self.assertEqual(record["stopped"], "after 61 operations, in round 5: no answer to forget_memories within 60s")

    def test_idle_is_each_counter_a_minute_and_a_day(self):
        climbing = iter([{"broker cpu": 10.0, "broker switches": 500, "broker memory": 1},
                         {"broker cpu": 13.0, "broker switches": 2000, "broker memory": 9}])
        waited = []
        with mock.patch.object(soak, "of_unit", lambda name, group: next(climbing)):
            quiet = soak.idle({"broker": "/b"}, 5, waited.append)
        self.assertEqual(waited, [300])
        self.assertEqual(quiet, {"broker cpu": 0.6, "broker switches": 300.0})


class Report(unittest.TestCase):
    def record(self, memory, cpu_each, broken=(), stopped=None):
        samples = [(n * 50, {"broker memory": memory, "broker cpu": n * cpu_each}) for n in range(1, 21)]
        return {"operations": {"chat": 600, "restart": 2}, "seconds": 3600, "samples": samples, "stopped": stopped,
                "broken": list(broken), "idle per day": {"broker cpu": 86.4, "broker switches": 432000.0}}

    def test_each_measure_is_where_it_settled_with_the_change_from_before(self):
        lines = soak.report(self.record(60 * MIB, 0.5), before=self.record(48 * MIB, 0.4))
        self.assertEqual(lines, [
            "602 operations in 3600s: 600 chat, 2 restart",
            "  broker cpu: 10.00 s per 1000 operations (+25% from 8.00 s)",
            "  broker memory: 60.0 MiB (+25% from 48.0 MiB)",
            "  idle, broker cpu: 86.40 s a day",
            "  idle, broker switches: 432000 a day",
            "nothing kept growing"])

    def test_without_a_run_before_there_is_no_change_and_what_grew_is_said(self):
        lines = soak.report(self.record(60 * MIB, 0.5, broken=[("broker memory", "kept growing: x")]))
        self.assertIn("  broker memory: 60.0 MiB", lines)
        self.assertEqual(lines[-1], "GREW broker memory: kept growing: x")
        self.assertNotIn("nothing kept growing", lines)

    def test_bytes_under_a_mebibyte_are_said_in_kibibytes(self):
        rule = soak.Rule("bytes", floor=0)
        self.assertEqual([soak.said(rule, n) for n in (28260, MIB - 1, MIB)], ["27.6 KiB", "1024.0 KiB", "1.0 MiB"])

    def test_a_stopped_run_says_so(self):
        lines = soak.report(self.record(60 * MIB, 0.5, stopped="after 9 operations, in round 1: gone"))
        self.assertEqual(lines[1], "STOPPED after 9 operations, in round 1: gone")
        self.assertNotIn("nothing kept growing", lines)


if __name__ == "__main__":
    unittest.main()
