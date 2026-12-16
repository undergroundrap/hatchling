"""The Room image probe reads what this build's supervisor says (#1211).

crates/hatchling-core/tests/room-readiness.txt is what it says: a Rust test
holds that file to `hatchling_core::room::readiness()`, and these hold the
probe to the file.
"""

import importlib.util
from io import BytesIO
from pathlib import Path
import unittest

SCRIPTS = Path(__file__).resolve().parent
SAID = SCRIPTS.parent / 'crates/hatchling-core/tests/room-readiness.txt'

spec = importlib.util.spec_from_file_location('room_image_startup', SCRIPTS / 'room-image-startup.py')
startup = importlib.util.module_from_spec(spec)
spec.loader.exec_module(startup)


def framed(said):
    return len(said).to_bytes(4, 'big') + said


class Readiness(unittest.TestCase):
    def setUp(self):
        self.said = SAID.read_bytes().removesuffix(b'\n')

    def test_what_this_builds_supervisor_says_is_ready(self):
        frames = BytesIO(framed(self.said) + b'what follows')
        read, names = startup.readiness(frames)
        self.assertEqual(read, framed(self.said))
        self.assertEqual(names, self.said.split(b' ')[1:])
        self.assertIn(b'start', names)
        self.assertEqual(frames.read(), b'what follows', 'only the first frame is read')

    def test_the_longest_readiness_is_read_and_a_longer_one_is_refused(self):
        longest = b'ready '.ljust(startup.READINESS_BYTES, b'a')
        self.assertEqual(startup.readiness(BytesIO(framed(longest)))[1], [longest[6:]])
        self.assertIsNone(startup.readiness(BytesIO(framed(longest + b'a')))[1])

    def test_anything_else_is_refused(self):
        refused = {
            'nothing': b'',
            'half a length': b'\0\0',
            'an empty frame': framed(b''),
            'a frame cut short': framed(self.said)[:-1],
            'ready with no names': framed(b'ready'),
            'ready and a space': framed(b'ready '),
            'two spaces': framed(b'ready  start'),
            'a space at the end': framed(self.said + b' '),
            'another first word': framed(b'steady start stop'),
            'a longer first word': framed(b'readystart stop'),
            'no length': self.said,
        }
        for why, sent in refused.items():
            with self.subTest(why):
                self.assertIsNone(startup.readiness(BytesIO(sent))[1])


if __name__ == '__main__':
    unittest.main()
