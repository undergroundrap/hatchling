"""Asking a script what it does never makes it do it (#1274).

Each script in scripts/ is run with `--help`, and with an option none has, in
a copy of what they'd change. Neither may touch the copy, the home folder or
the folder it's run from, or start a program that builds, fetches or
publishes: stand-ins for those say if they were.

    python3 -m unittest discover -s scripts -p 'test_script_help.py' -v
"""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
# What the scripts write in, or read before they'd write.
COPIED = ('scripts', 'changelog.d', 'CHANGELOG.md', 'docs/examples', 'crates/hatchling-dev/seeds',
          'crates/hatchling-adversarial/src/syscall_table.rs')
# Not commands: a file others source or import, and the Room's own `git`.
NOT_RUN = ('in-build-root.sh', 'hosted_model_support.py', 'room-image-git.sh')
# These act when run with nothing, or take any word as a folder to make, so
# each must answer `--help`. The others need more than one word to act, and
# may refuse it with their usage instead.
ANSWERS = ('changelog-gather.py', 'check.sh', 'ci-apt-update.sh', 'ci-browser-debs.sh', 'fetch-test-browser.sh',
           'gen_seccomp_catalog.py', 'gen_seed_fixture.py',
           'mutant-watchdog.sh', 'mutate-targeted.sh', 'publish-crates.sh', 'release-artifacts.sh',
           'release-installer.sh', 'room-disk-probe.sh', 'room-image-proof.sh', 'room-image-supervisor.sh',
           'root-pass.sh', 'setup-trusted-publishing.sh')
# Its other arguments are cargo-mutants' own, for cargo-mutants to refuse.
PASSES_ON = ('mutate-targeted.sh',)
STAND_INS = ('cargo', 'cargo-deny', 'cargo-nextest', 'curl', 'gh', 'git', 'mmdebstrap', 'npm', 'rustc', 'sudo',
             'unshare', 'wsl')


def commands():
    """The scripts someone can run, by name."""
    return sorted(path.name for path in (ROOT / 'scripts').iterdir()
                  if path.suffix in ('.py', '.sh') and not path.name.startswith('test_') and path.name not in NOT_RUN)


def state(folder):
    """Everything in `folder`: a file written again with the same bytes shows by its time."""
    return {str(path.relative_to(folder)): (path.stat().st_mtime_ns, path.read_bytes()) if path.is_file() else None
            for path in folder.rglob('*')}


class HelpTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.scratch = Path(scratch.name)
        self.tree = self.scratch / 'tree'
        for name in COPIED:
            to = self.tree / name
            to.parent.mkdir(parents=True, exist_ok=True)
            if (ROOT / name).is_dir():
                shutil.copytree(ROOT / name, to, ignore=shutil.ignore_patterns('__pycache__'))
            else:
                shutil.copy(ROOT / name, to)
        # A run's outcomes, which a new run takes away first.
        (self.tree / 'mutants.out').mkdir()
        (self.tree / 'mutants.out' / 'outcomes.json').write_text('{}', encoding='utf-8')
        # Where the mutation watchdog looks when it isn't told.
        (self.scratch / 'home' / 'workspace' / 'hatchling').mkdir(parents=True)
        (self.scratch / 'from').mkdir()
        self.bin = self.scratch / 'bin'
        self.bin.mkdir()
        for name in STAND_INS:
            stand_in = self.bin / name
            stand_in.write_text(f'#!/bin/sh\necho {name} >> "$HATCHLING_TEST_STARTED"\nexit 1\n',
                                encoding='utf-8', newline='\n')
            stand_in.chmod(0o755)

    def run_script(self, name, argument):
        """Runs the copy's script `name` with `argument`: what it said, and
        what it touched or started."""
        started = self.scratch / 'started'
        # On Windows a program without SystemDrive makes a folder of that name where it stands.
        env = {name: os.environ[name] for name in ('SystemDrive', 'SystemRoot') if name in os.environ}
        env |= {'PATH': os.pathsep.join([str(self.bin), os.environ['PATH']]), 'HOME': str(self.scratch / 'home'),
                'HATCHLING_TEST_STARTED': str(started), 'PYTHONDONTWRITEBYTECODE': '1'}
        program = sys.executable if name.endswith('.py') else shutil.which('bash')
        before = state(self.scratch)
        try:
            result = subprocess.run([program, str(self.tree / 'scripts' / name), argument], cwd=self.scratch / 'from',
                                    env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=10)
        except subprocess.TimeoutExpired:
            self.fail(f'{name} {argument} was still running after 10 s')
        after = state(self.scratch)
        touched = sorted(path for path in before.keys() | after.keys() if before.get(path, '') != after.get(path, ''))
        return result, touched

    def test_asked_what_it_does_no_script_does_it(self):
        for name in commands():
            with self.subTest(name):
                result, touched = self.run_script(name, '--help')
                self.assertEqual(touched, [], result.stdout + result.stderr)

    def test_a_script_that_acts_at_once_answers_help(self):
        for name in ANSWERS:
            with self.subTest(name):
                result, _ = self.run_script(name, '--help')
                self.assertEqual(result.returncode, 0, result.stderr)
                # What it's for, not a line of usage alone.
                self.assertGreater(len(result.stdout.splitlines()), 3, result.stdout)
                self.assertNotIn('set -', result.stdout)

    def test_an_option_a_script_doesnt_know_is_refused_and_nothing_is_done(self):
        for name in commands():
            if name in PASSES_ON:
                continue
            with self.subTest(name):
                result, touched = self.run_script(name, '--no-such-option')
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertEqual(touched, [], result.stdout + result.stderr)

    def test_the_lists_name_scripts_there_are(self):
        there = {path.name for path in (ROOT / 'scripts').iterdir()}
        self.assertEqual({name for name in (*NOT_RUN, *ANSWERS, *PASSES_ON) if name not in there}, set())


if __name__ == '__main__':
    unittest.main()
