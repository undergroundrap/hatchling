"""fuzz/lock.py pins what fuzzing adds, and takes nothing else (#1181)."""

import unittest

import lock


def package(name, version="1.0.0", checksum="aa", needs=()):
    text = f'[[package]]\nname = "{name}"\nversion = "{version}"\n'
    if checksum:
        text += f'source = "registry"\nchecksum = "{checksum}"\n'
    if needs:
        text += "dependencies = [\n" + "".join(f' "{need}",\n' for need in needs) + "]\n"
    return text


def lockfile(*packages):
    return "# Generated\nversion = 4\n\n" + "\n".join(packages)


SHIPPED = lockfile(package("hatchling-core", checksum=None), package("serde", needs=["serde_core"]))
ADDED = "# Why.\n\n" + package("fuzzer", needs=["serde"])


class Lock(unittest.TestCase):
    def test_the_two_are_one_lockfile_with_each_package_once(self):
        both = lock.together(SHIPPED, ADDED)
        self.assertTrue(both.startswith(SHIPPED))
        self.assertEqual(list(lock.entries(both)), [
            ("hatchling-core", "1.0.0", None), ("serde", "1.0.0", "aa"), ("fuzzer", "1.0.0", "aa")])
        self.assertIn(' "serde",\n', both.split("fuzzer")[1], "what it needs is kept")
        self.assertEqual(lock.together(both, ADDED), both)

    def test_only_what_neither_pins_is_found(self):
        own = package("hatchling-fuzz", checksum=None)
        pinned = lockfile(own, package("serde"), package("fuzzer"))
        self.assertEqual(lock.unpinned(pinned, SHIPPED, ADDED), [])
        new = [package("other"), package("fuzzer", version="1.0.1"), package("serde", checksum="bb")]
        for entry in new:
            with self.subTest(entry):
                self.assertEqual(lock.unpinned(lockfile(own, package("serde"), entry), SHIPPED, ADDED), [entry])


if __name__ == "__main__":
    unittest.main()
