"""Tests for packaging/another-hatchling.sh, the installer's check that no
other Hatchling runs on this machine (#1099).

scripts/install.sh itself is run, with stand-ins on its PATH: `id` says it's
root, and `find` answers with what the service's control group holds. The
folder it's given to install from is empty, so an install that isn't refused
stops there, before it makes anything.

    python3 -m unittest discover -s scripts -p 'test_another_hatchling.py' -v
"""

from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

INSTALLER = Path(__file__).resolve().parent / "install.sh"
GROUP = "/sys/fs/cgroup/system.slice/hatchling.service"
REFUSED = "another Hatchling is running on this machine"
WENT_ON = "holds no hatchling-broker"


@unittest.skipUnless(os.uname().sysname == "Linux", "the installer is run by Linux's sh")
class AnotherHatchlingTest(unittest.TestCase):
    def setUp(self) -> None:
        made = tempfile.TemporaryDirectory(prefix="hatchling-another-test.")
        self.addCleanup(made.cleanup)
        self.dir = Path(made.name)
        self.bin = self.dir / "bin"
        self.bin.mkdir()
        self.stand_in("id", 'case "$1" in -u) echo 0 ;; *) echo owner ;; esac')
        self.stand_in("systemctl", "exit 0")

    def stand_in(self, name: str, body: str) -> None:
        path = self.bin / name
        path.write_text(f"#!/bin/sh\n{body}\n")
        path.chmod(0o755)

    def install(self, group: str) -> str:
        """What install.sh says, with a control group whose processes are `group`."""
        self.stand_in("find", f"[ \"$1\" = {GROUP} ] || exit 1\n{group}")
        release = self.dir / "release"
        release.mkdir(exist_ok=True)
        ran = subprocess.run(
            ["sh", str(INSTALLER), "--from", str(release), "--hosted", "openrouter"],
            env={"PATH": f"{self.bin}:/usr/bin:/bin", "SUDO_UID": "1000"},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(ran.returncode, 1, ran.stderr)
        self.assertEqual(ran.stdout, "", "nothing had begun")
        self.assertEqual(list(release.iterdir()), [])
        return ran.stderr

    def test_one_in_another_distro_stops_it(self) -> None:
        for name, group in (("alone", "echo 0"), ("among others", "printf '412\\n0\\n10\\n'")):
            with self.subTest(name):
                said = self.install(group)
                self.assertIn(REFUSED, said)
                self.assertNotIn(WENT_ON, said)

    def test_its_own_an_empty_group_and_none_dont(self) -> None:
        for name, group in (
            ("its own, updated", "printf '10\\n100\\n412\\n'"),
            ("empty, left by a stopped distro", "exit 0"),
            ("none", f"echo 'find: {GROUP}: No such file or directory' >&2; exit 1"),
        ):
            with self.subTest(name):
                said = self.install(group)
                self.assertNotIn(REFUSED, said)
                self.assertIn(WENT_ON, said)


if __name__ == "__main__":
    unittest.main()
