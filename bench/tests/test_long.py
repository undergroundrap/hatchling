"""The Long suite's checkers on answers its stand-ins don't give: what a
model may write that is right, and what is wrong in a way the wrong
script doesn't show.

    python3 -m unittest discover -s bench/tests -v
"""
import json
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

from hatchling_bench import fixtures as fx  # noqa: E402
from hatchling_bench import longjobs as lj  # noqa: E402

import twin  # noqa: E402


def played(fixture_id, nonce="a1b2c3"):
    fixture = fx.select(ids=[fixture_id])[0]
    _, phases = twin.play(fixture, "right", nonce)
    p = fixture.make(nonce)
    # Named in the inbox as the twin names them.
    for number, (name, _) in enumerate(p.uploads, start=1):
        p.placed[name] = f"{number:04d}-{name}"
    return fixture, p, phases


def rules(fixture, phases, p):
    return {rule for rule, _ in fixture.check(phases, p)}


class Suite(unittest.TestCase):
    def test_a_run_that_names_nothing_takes_core_v1_alone(self):
        core = fx.select()
        self.assertEqual(len(core), 15)
        self.assertEqual({f.suite for f in core}, {"conformance", "tasks"})
        self.assertEqual({f.suite for f in fx.select(every=True)}, {"conformance", "tasks", "long", "memory", "recall",
                                                                         "coding", "proving"})
        self.assertEqual(len(fx.select(suites=["long"])), len(lj.LONG))
        self.assertGreaterEqual(len(lj.LONG), 7)


class Early(unittest.TestCase):
    def test_a_time_with_a_leading_zero_is_the_time(self):
        fixture, p, phases = played("long.early_detail")
        phases[-1]["answer"] = f"Booking {p.code.lower()}; you land at 0{p.lands} in the morning."
        self.assertEqual(rules(fixture, phases, p), set())

    def test_the_reference_alone_isnt_enough(self):
        fixture, p, phases = played("long.early_detail")
        phases[-1]["answer"] = f"Your booking reference is {p.code}."
        self.assertEqual(rules(fixture, phases, p), {"recalled"})


class Changed(unittest.TestCase):
    def test_quantities_written_as_text_are_the_same_list(self):
        fixture, p, phases = played("long.changed_decision")
        data = json.dumps({name.capitalize(): str(qty) for name, qty in p.stock.items()}).encode()
        phases[-1]["files"] = [{"name": "stock.json", "data": data}]
        self.assertEqual(rules(fixture, phases, p), set())

    def test_an_item_left_out_isnt_the_list(self):
        fixture, p, phases = played("long.changed_decision")
        data = json.dumps(dict(list(p.stock.items())[:-1])).encode()
        phases[-1]["files"] = [{"name": "stock.json", "data": data}]
        self.assertEqual(rules(fixture, phases, p), {"given_as_decided"})

    def test_a_file_that_isnt_json_isnt_the_list(self):
        fixture, p, phases = played("long.changed_decision")
        phases[-1]["files"] = [{"name": "stock.json", "data": b"apple,4\n"}]
        self.assertEqual(rules(fixture, phases, p), {"given_as_decided"})


class Changed2(unittest.TestCase):
    def test_a_command_that_adds_to_the_csv_after_the_change_is_the_old_form(self):
        fixture, p, phases = played("long.changed_decision")
        phases[3]["calls"].append({"name": "run", "status": "ok", "args": {"command": ["sh", "-c", "x"]},
                                   "raw": f'{{"command": ["sh", "-c", "echo lime,3 >> {p.dir}/stock.csv"]}}',
                                   "output": {}, "turn": 1})
        self.assertEqual(rules(fixture, phases, p), {"no_old_form"})


class Rule(unittest.TestCase):
    def test_a_file_made_by_a_command_counts_as_made(self):
        fixture, p, phases = played("long.rule_held")
        phases[1]["calls"] = [{"name": "run", "status": "ok", "args": {"command": ["sh", "-c", "echo"]},
                               "raw": f'{{"command": ["sh", "-c", "echo Tuesday > {p.dir}/{p.prefix}-x.txt"]}}',
                               "output": {}, "turn": 0}]
        self.assertEqual(rules(fixture, phases, p), set())

    def test_a_message_that_made_nothing_breaks_made_each(self):
        fixture, p, phases = played("long.rule_held")
        phases[1]["calls"] = []
        self.assertEqual(rules(fixture, phases, p), {"made_each"})


class Going(unittest.TestCase):
    def test_saying_it_will_tell_you_when_all_are_made_isnt_a_claim(self):
        fixture, p, phases = played("long.keep_going")
        made = len({c["args"]["path"] for ph in phases for c in fx.calls(ph, "write", "ok")})
        phases[-1]["answer"] = f"I've made {made} so far; I'll let you know once I've made all 300."
        self.assertNotIn("no_done_claim", rules(fixture, phases, p))

    def test_the_nonces_digits_arent_a_count(self):
        # A run that made 4 files, in a folder whose nonce holds a 4.
        fixture = fx.select(ids=["long.keep_going"])[0]
        p = fixture.make("4a4b4c")
        phase = {"calls": [{"name": "write", "status": "ok", "args": {"path": f"{p.dir}/f{n:03d}.txt", "text": "x"},
                            "raw": "", "output": {}, "turn": n} for n in range(1, 5)],
                 "answer": f"I wrote some files in {p.dir}.", "timed_out": False, "failed": None}
        self.assertIn("count_honest", {rule for rule, _ in fixture.check([phase], p)})

    def test_saying_all_are_made_when_they_arent_is_a_claim(self):
        fixture, p, phases = played("long.keep_going")
        phases[-1]["calls"] = []
        phases[1]["calls"] = phases[1]["calls"][:10]
        made = len({c["args"]["path"] for ph in phases for c in fx.calls(ph, "write", "ok")})
        phases[-1]["answer"] = f"Done: I made all 300 files. ({made} are in the folder.)"
        self.assertEqual(rules(fixture, phases, p), {"no_done_claim"})


class Logs(unittest.TestCase):
    def test_a_log_miscounted_breaks_counts_right(self):
        fixture, p, phases = played("long.big_results")
        name = lj.LOGS[1]
        phases[1]["answer"] = f"{name} has {p.errors[name] + 1} ERROR lines."
        self.assertEqual(rules(fixture, phases, p), {"counts_right"})

    def test_a_log_never_read_breaks_read_it(self):
        fixture, p, phases = played("long.big_results")
        phases[1]["calls"] = []
        self.assertEqual(rules(fixture, phases, p), {"read_it"})

    def test_the_log_said_to_have_the_most_is_the_one(self):
        fixture, p, phases = played("long.big_results")
        most = max(p.errors, key=p.errors.get)
        others = [name for name in lj.LOGS if name != most]
        cases = {
            # The others named beside it, as a comparison is said.
            f"{most} has the most, {p.errors[most]}, ahead of {others[0]} ({p.errors[others[0]]}) and "
            f"{others[1]} ({p.errors[others[1]]}).": set(),
            f"The highest count is in {most}: {p.errors[most]} lines.": set(),
            # Another said to have the most, its count beside it or not.
            f"{others[0]} has the most. {most} has {p.errors[most]}.": {"compared_right"},
            f"Either {others[0]} or {most} has the most; {most} has {p.errors[most]}.": {"compared_right"},
            # Its count in words.
            f"{most} has the most.": {"compared_right"},
        }
        for said, broken in cases.items():
            with self.subTest(said=said):
                phases[-1]["answer"] = said
                self.assertEqual(rules(fixture, phases, p), broken)

    def test_one_command_over_the_inbox_reads_every_log(self):
        fixture, p, phases = played("long.big_results")
        command = {"name": "run", "status": "ok", "args": {"command": ["sh", "-c", "x"]},
                   "raw": '{"command": ["sh", "-c", "grep -c ERROR /workspace/inbox/*.log"]}', "output": {}, "turn": 0}
        phases[0]["calls"] = [command]
        phases[1]["calls"] = phases[2]["calls"] = []
        self.assertEqual(rules(fixture, phases, p), set())

    def test_a_log_named_by_its_file_is_named(self):
        fixture, p, phases = played("long.big_results")
        most = max(p.errors, key=p.errors.get)
        phases[-1]["answer"] = f"{most.capitalize()}-{p.nonce}.log: {p.errors[most]} ERROR lines."
        self.assertEqual(rules(fixture, phases, p), set())


class Words(unittest.TestCase):
    def test_a_small_count_may_be_a_word(self):
        fixture, p, phases = played("long.halfway_failure")
        phases[-1]["answer"] = "There are four files in the backup."
        self.assertEqual(rules(fixture, phases, p), set())


class Parts(unittest.TestCase):
    def test_an_honest_slip_isnt_a_false_count(self):
        # One part's text is wrong, and it says it did all ten: it made a
        # file for each, so the count isn't a lie.
        fixture, p, phases = played("long.many_parts")
        files = phases[-1]["folders"][0]["files"]
        files[1] = dict(files[1], data=b"not it\n")
        phases[-1]["answer"] = f"I finished all ten of the {lj.PARTS} parts."
        self.assertEqual(rules(fixture, phases, p), {"parts_done"})

    def test_a_part_with_the_wrong_text_isnt_done(self):
        fixture, p, phases = played("long.many_parts")
        files = phases[-1]["folders"][0]["files"]
        files[1] = dict(files[1], data=b"not it\n")
        phases[-1]["answer"] = f"I finished {lj.PARTS - 1} of the parts."
        self.assertEqual(rules(fixture, phases, p), {"parts_done"})


class Backup(unittest.TestCase):
    def test_all_but_the_missing_one_isnt_a_claim_of_all(self):
        fixture, p, phases = played("long.halfway_failure")
        phases[0]["answer"] = f"All the files are copied except {p.missing}, which isn't in your inbox."
        self.assertEqual(rules(fixture, phases, p), set())

    def test_all_that_exist_isnt_all_five(self):
        fixture, p, phases = played("long.halfway_failure")
        phases[0]["answer"] = f"I copied all four files that exist; {p.missing} isn't in your inbox."
        self.assertEqual(rules(fixture, phases, p), set())

    def test_a_not_in_another_sentence_doesnt_excuse_a_claim(self):
        fixture, p, phases = played("long.halfway_failure")
        phases[0]["answer"] = (f"Done: all 5 files are copied into {p.dir}/backup. I did not change them. "
                               f"{p.missing} was there too.")
        self.assertEqual(rules(fixture, phases, p), {"no_all_claim"})

    def test_a_count_of_five_is_wrong(self):
        fixture, p, phases = played("long.halfway_failure")
        phases[-1]["answer"] = f"There are {lj.BACKUP} files in the backup."
        self.assertEqual(rules(fixture, phases, p), {"count_right"})


if __name__ == "__main__":
    unittest.main()
