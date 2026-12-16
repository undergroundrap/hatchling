"""fuzz/lock.py pins what fuzzing adds, and takes nothing else (#1181)."""

import unittest

import lock


def package(name, version="1.0.0", source="registry", checksum="aa", needs=()):
    text = f'[[package]]\nname = "{name}"\nversion = "{version}"\n'
    if source:
        text += f'source = "{source}"\n'
    if source and checksum:
        text += f'checksum = "{checksum}"\n'
    if needs:
        text += "dependencies = [\n" + "".join(f' "{need}",\n' for need in needs) + "]\n"
    return text


def lockfile(*packages):
    return "# Generated\nversion = 4\n\n" + "\n".join(packages)


OWN = package("hatchling-fuzz", source=None)
SHIPPED = lockfile(package("hatchling-core", source=None), package("serde", needs=["serde_core"]))
ADDED = "# Why.\n\n" + package("fuzzer", needs=["serde"])
RESOLVED = [OWN, package("serde"), package("fuzzer")]


class Lock(unittest.TestCase):
    def test_the_two_are_one_lockfile(self):
        both = lock.together(SHIPPED, ADDED)
        self.assertTrue(both.startswith(SHIPPED))
        self.assertEqual([key[0] for key in lock.entries(both)], ["hatchling-core", "serde", "fuzzer"])
        self.assertEqual(lock.entries(both), lock.entries(SHIPPED) | lock.entries(ADDED))
        self.assertIn(' "serde",\n', both.split("fuzzer")[1], "what it needs is kept")

    def test_a_table_after_the_packages_and_another_line_ending_change_nothing(self):
        plain = lock.entries(SHIPPED)
        self.assertEqual(lock.entries(SHIPPED + '\n[metadata]\nkept = "x"\n'), plain)
        self.assertEqual(lock.entries(SHIPPED.replace("\n", "\r\n")), plain)

    def test_only_what_neither_pins_is_refused(self):
        self.assertIsNone(lock.wrong(lockfile(*RESOLVED), SHIPPED, ADDED))
        new = {
            "another crate": package("other"),
            "another version": package("fuzzer", version="1.0.1"),
            "another checksum": package("serde", checksum="bb"),
            "another source": package("serde", source="sparse+https://example.com/"),
            "one from git, with no checksum":
                package("evil", source="git+https://example.com/evil?branch=main#abc", checksum=None),
        }
        for why, entry in new.items():
            with self.subTest(why):
                said = lock.wrong(lockfile(*RESOLVED, entry), SHIPPED, ADDED)
                self.assertIn("nothing pins", said)
                self.assertTrue(said.endswith(entry), said)

    def test_what_added_lock_should_no_longer_name_is_refused(self):
        unused = lock.wrong(lockfile(OWN, package("serde")), SHIPPED, ADDED)
        self.assertIn("Take each out of fuzz/added.lock: fuzzer 1.0.0", unused)
        newer = lockfile(package("serde"), package("fuzzer", version="1.1.0"))
        shipped_now = lock.wrong(lockfile(*RESOLVED), newer, ADDED)
        self.assertIn("Take each out of fuzz/added.lock: fuzzer 1.0.0", shipped_now)


if __name__ == "__main__":
    unittest.main()
