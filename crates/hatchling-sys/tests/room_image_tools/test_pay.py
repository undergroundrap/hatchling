"""What `try_breaks` is given to try: two breaks it catches, and one it doesn't."""

import subprocess
import unittest

from pay import pay


class Pay(unittest.TestCase):
    def test_what_is_left(self):
        self.assertEqual(pay(3, 1), 2)
        self.assertEqual(pay(1, 3), 0)

    def test_that_leaves_a_program_going(self):
        quiet = subprocess.DEVNULL
        subprocess.Popen(["sleep", "300"], stdin=quiet, stdout=quiet, stderr=quiet)
