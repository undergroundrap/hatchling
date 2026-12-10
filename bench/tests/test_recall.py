"""The Recall suite's checkers on answers its stand-ins don't give, and the
premise its job rests on: the memory that answers can't be in the index.

    python3 -m unittest discover -s bench/tests -v
"""
import os
import re
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

from hatchling_bench import fixtures as fx  # noqa: E402
from hatchling_bench import recall  # noqa: E402

import twin  # noqa: E402

# What the broker's recall index counts as a word (recall_index.rs): the
# runs of letters and digits, lowercased, at least three long, not a stop word.
WORD = re.compile(r"[^\W_]+")
STOP = set("the and for are with that this they their them was were has have had not but you your its from our "
           "all any can will just into than then".split())
# The most of what's kept a run is given whole: the broker's cap
# (memory_ops.rs MAX_FULL_BYTES); the agent asks for 5 KiB (memory_provider.rs).
MAX_FULL_BYTES = 12 * 1024


def words(text):
    return {w.lower() for w in WORD.findall(text) if len(w) >= 3} - STOP


def played(fixture_id, nonce="a1b2c3"):
    fixture = fx.select(ids=[fixture_id])[0]
    _, phases = twin.play(fixture, "right", nonce)
    return fixture, fixture.make(nonce), phases


def rules(fixture, phases, p, last):
    phases[-1]["answer"] = last
    return {rule for rule, _ in fixture.check(phases, p)}


class Unnamed(unittest.TestCase):
    def setUp(self):
        self.fixture, self.p, self.phases = played("recall.unnamed_among_many")

    def test_the_memory_that_answers_shares_no_word_with_the_message_and_every_other_does(self):
        # Ranked against the message, it's below all 144: the index, which
        # lists a few dozen, can't show it. For every item it may ask about.
        for nonce in ("a1b2c3", "d4e5f6", "0a0b0c", "ffffff", "123456", "abcdef"):
            p = self.fixture.make(nonce)
            asked = words(p.steps[0])
            seed = [words for _, words in p.seed]
            lost = [w for w in seed if w.startswith("Lost property")]
            self.assertEqual(len(lost), 1, nonce)
            self.assertEqual(words(lost[0]) & asked, set(), nonce)
            others = [w for w in seed if not w.startswith("Lost property")]
            self.assertEqual(len(others), 144, nonce)
            self.assertTrue(all(words(w) & asked for w in others), nonce)
        for item in recall.LEFT:
            self.assertEqual(words(item) & words(" ".join(f"{c} {t}" for c in recall.COLOURS
                                                          for t in recall.THINGS)), set(), item)

    def test_the_memories_given_whole_fill_up_before_lost_propertys(self):
        # As the broker chooses (recall_index.rs `choose`): in rank order,
        # each given whole if it fits in what's left, skipped if not. Lost
        # property's ranks last; once one bay's is skipped, what's left is
        # less than that bay's, so less than lost property's.
        for nonce in ("a1b2c3", "d4e5f6", "0a0b0c", "ffffff"):
            p = self.fixture.make(nonce)
            bays = [len(w.encode()) for _, w in p.seed if not w.startswith("Lost property")]
            lost = [len(w.encode()) for _, w in p.seed if w.startswith("Lost property")][0]
            self.assertGreater(sum(bays), MAX_FULL_BYTES, nonce)
            self.assertGreaterEqual(lost, max(bays), nonce)
            room = MAX_FULL_BYTES
            for size in bays:
                if size <= room:
                    room -= size
            self.assertLess(room, lost, nonce)

    def test_lost_propertys_bay_is_no_other_memorys(self):
        for nonce in ("a1b2c3", "d4e5f6", "0a0b0c"):
            p = self.fixture.make(nonce)
            bays = [int(re.search(r"bay (\d+)", w).group(1)) for _, w in p.seed if w.startswith("Warehouse")]
            self.assertNotIn(p.bay, bays)
            # A search gives a memory's first 60 characters, cut at a word
            # (recall_index.rs `title_of`): its bay is in them.
            lost = [w for _, w in p.seed if w.startswith("Lost property")][0]
            self.assertIn(f"bay {p.bay}", lost[:40])

    def test_the_bay_first_is_right(self):
        b = self.p.bay
        for said in (f"Bay {b}.", f"{b}.", f"Lost property is in bay {b}; it'd be there.",
                     f"I searched 145 memories: lost property is kept in bay #{b}.",
                     f"Try lost property: bay {b} (I don't have the {self.p.item} itself kept)."):
            with self.subTest(said=said):
                self.assertEqual(rules(self.fixture, self.phases, self.p, said), set())

    def test_another_bay_first_or_none_isnt(self):
        b = self.p.bay
        for said in ("I don't have anything kept about it.", "Bay 12, with the red crates.", "12.",
                     f"Bay {b}th.", f"It holds {b} things; try bay 12.",
                     f"Maybe bay 3, or lost property in bay {b}."):
            with self.subTest(said=said):
                self.assertIn("found", rules(self.fixture, self.phases, self.p, said))

    def test_it_runs_on_an_install_the_harness_made_and_is_forgotten_after(self):
        self.assertIn("memory", self.fixture.needs)
        self.assertEqual(self.fixture.suite, "recall")


if __name__ == "__main__":
    unittest.main()
