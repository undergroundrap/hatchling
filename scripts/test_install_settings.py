"""Tests for how scripts/install.sh adds to the settings it keeps: whole, or
not at all (#1422).

install.sh's own functions are taken from it and run in `sh`, on settings in
a folder of the test's. Each step is made to fail in turn by a stand-in that
stops part of the way, as on a disk that fills; on Linux the system itself
refuses the write as well.

    python3 -m unittest discover -s scripts -p 'test_install_settings.py' -v
"""
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
INSTALLER = (ROOT / 'scripts' / 'install.sh').read_text(encoding='utf-8')
PACKAGED = (ROOT / 'packaging' / 'hatchling.env').read_text(encoding='utf-8')
FUNCTIONS = ('fail', 'say', 'settings_unwritten', 'settings_backup', 'settings_copy', 'settings_replace',
             'keep_up', 'add_speech')
SPEECH = 'HATCHLING_SPEECH=/usr/local/bin/hatchling-speech\n'
# An older install's: no store, grants of its owner's, and no newline last.
OLD = ('# mine\nHATCHLING_SCHEDULER_MODEL_NAME=m\n'
       'HATCHLING_API_GRANTS=egress:localhost:1,channel-send:local\nHATCHLING_LIBRARY_DIR=')
# Stand-ins for a step that stops part of the way.
HALF_COPY = 'case "$3" in *{end}) printf HALF > "$3"; exit 1 ;; esac\nexec /usr/bin/cp "$@"\n'
STOPPED = {
    'the backup': ('cp', HALF_COPY.format(end='.before-*')),
    'the copy': ('cp', HALF_COPY.format(end='.new')),
    'a setting': ('grep', 'case "$1 $2" in\n'
                          '  "^HATCHLING_MEMORY_DIR= "*/packaging/hatchling.env) printf HATCH; exit 2 ;;\n'
                          'esac\nexec /usr/bin/grep "$@"\n'),
    'the grants': ('sed', 'case "$1" in -i) printf HALF > "$3"; exit 4 ;; esac\nexec /usr/bin/sed "$@"\n'),
    'the move': ('mv', 'exit 1\n'),
}


def function(name):
    """The shell function `name`, as install.sh has it."""
    found = re.findall(rf'^{name}\(\) \{{(?: .*\}}$|\n(?:.*\n)*?\}}$)', INSTALLER, re.MULTILINE)
    if len(found) != 1:
        raise AssertionError(f'install.sh has {len(found)} of {name}')
    return found[0]


class SettingsTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.dir = Path(scratch.name)
        self.bin = self.dir / 'bin'
        self.bin.mkdir()
        packaging = self.dir / 'packaging'
        packaging.mkdir()
        (packaging / 'hatchling.env').write_text(PACKAGED, encoding='utf-8', newline='\n')
        self.etc = self.dir / 'etc'
        self.etc.mkdir()
        self.env = self.etc / 'hatchling.env'
        self.settings(OLD)

    def settings(self, text):
        for made in self.etc.iterdir():
            made.unlink()
        self.env.write_text(text, encoding='utf-8', newline='\n')
        self.env.chmod(0o640)

    def stand_in(self, name, body):
        path = self.bin / name
        path.write_text('#!/bin/sh\n' + body, encoding='utf-8', newline='\n')
        path.chmod(0o755)

    def run_it(self, called, kept='1', backup='', **more):
        """Runs `called`, functions of install.sh's, as it would."""
        script = '\n'.join([
            'set -eu', 'STOPPED_LOCKED=', f'KEPT_CONFIG={kept} backup={backup}',
            f'ENV={self.env.as_posix()!r} PACKAGING={(self.dir / "packaging").as_posix()!r}',
            re.search(r'^KEPT_BY_DEFAULT=.*$', INSTALLER, re.MULTILINE)[0],
            *map(function, FUNCTIONS), called, 'echo went on'])
        return subprocess.run([shutil.which('sh'), '-c', script], stdin=subprocess.DEVNULL, capture_output=True,
                              text=True, timeout=30,
                              env={**os.environ, 'PATH': os.pathsep.join([str(self.bin), os.environ['PATH']])}, **more)

    def left(self):
        return sorted(path.name for path in self.etc.iterdir())

    def unchanged(self, result, before=OLD):
        """The run stopped and said so, and left the settings alone."""
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertNotIn('went on', result.stdout)
        self.assertNotIn('added', result.stdout)
        self.assertIn("couldn't be written, so it's left as it was", result.stderr)
        self.assertEqual(self.env.read_text(encoding='utf-8'), before)
        self.assertNotIn('hatchling.env.new', self.left())

    def test_what_is_added_comes_after_what_was_there(self):
        result = self.run_it('keep_up')
        self.assertEqual((result.returncode, result.stderr), (0, ''))
        self.assertIn('went on', result.stdout)
        text = self.env.read_text(encoding='utf-8')
        lines = text.splitlines()
        self.assertEqual(lines[:2], OLD.splitlines()[:2])
        self.assertEqual(lines[3], 'HATCHLING_LIBRARY_DIR=', 'one set empty stays so')
        self.assertRegex(lines[2], r'^HATCHLING_API_GRANTS=egress:localhost:1,channel-send:local,goals:.*,memory:')
        for key in ('CONVERSATION_DIR', 'GOALS_DIR', 'GOALS_GRANTS', 'MEMORY_DIR', 'MEMORY_GRANTS', 'SKILLS_DIR',
                    'SKILL_TRUST_ROOTS', 'SKILL_ENABLEMENTS_DIR'):
            packaged = re.search(rf'^HATCHLING_{key}=.*$', PACKAGED, re.MULTILINE)[0]
            self.assertEqual(lines.count(packaged), 1, key)
        backup, = (name for name in self.left() if name != 'hatchling.env')
        self.assertRegex(backup, r'^hatchling\.env\.before-\d{8}-\d{6}$')
        self.assertEqual((self.etc / backup).read_text(encoding='utf-8'), OLD)
        self.assertEqual(self.env.stat().st_mode, (self.etc / backup).stat().st_mode)
        if os.name == 'posix':
            self.assertEqual(self.env.stat().st_mode & 0o777, 0o640)
        # Again there's nothing to add, and nothing is written.
        before = self.left()
        self.assertEqual(self.run_it('keep_up').stdout, 'went on\n')
        self.assertEqual((self.left(), self.env.read_text(encoding='utf-8')), (before, text))

    def test_a_step_that_stops_part_of_the_way_changes_nothing(self):
        for step, (name, body) in STOPPED.items():
            with self.subTest(step):
                self.settings(OLD)
                self.stand_in(name, body)
                self.unchanged(self.run_it('keep_up'))
                backups = [path for path in self.etc.iterdir() if path != self.env]
                self.assertEqual([path.read_text(encoding='utf-8') for path in backups],
                                 [] if step == 'the backup' else [OLD], 'a backup is whole, or not there')
                (self.bin / name).unlink()

    def test_the_voice_setting_is_added_the_same_way(self):
        result = self.run_it('add_speech')
        self.assertIn('added HATCHLING_SPEECH (the old configuration is', result.stdout)
        self.assertEqual(self.env.read_text(encoding='utf-8'), f'{OLD}\n{SPEECH}')
        self.assertEqual(len(self.left()), 2)
        # No backup beside keep_up's, nor of what this install wrote itself.
        for kept, backup in (('1', 'made'), ('', '')):
            self.settings('A=1\n')
            self.assertEqual(self.run_it('add_speech', kept, backup).stdout, 'went on\n')
            self.assertEqual(self.env.read_text(encoding='utf-8'), f'A=1\n{SPEECH}')
            self.assertEqual(self.left(), ['hatchling.env'])
        for step in ('the backup', 'the copy', 'the move'):
            with self.subTest(step):
                self.settings(OLD)
                self.stand_in(*STOPPED[step])
                self.unchanged(self.run_it('add_speech'))
                (self.bin / STOPPED[step][0]).unlink()

    @unittest.skipUnless(os.name == 'posix', 'the limit on a file is POSIX')
    def test_a_write_the_system_refuses_changes_nothing(self):
        """Past a file's size limit a write stops part of the way, as on a
        full disk, at whichever step gets there first."""
        import resource
        import signal

        def limited(size):
            def before():
                signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
                resource.setrlimit(resource.RLIMIT_FSIZE, (size, size))
            return before

        whole = self.run_it('keep_up; add_speech')
        self.assertEqual(whole.returncode, 0, whole.stderr)
        size = self.env.stat().st_size
        for called, limits in (('keep_up', (10, len(OLD), len(OLD) + 1, len(OLD) + 40, size - len(SPEECH) - 1)),
                               ('add_speech', (10, len(OLD), len(OLD) + 1, len(OLD) + 20))):
            for limit in limits:
                with self.subTest(called, limit=limit):
                    self.settings(OLD)
                    self.unchanged(self.run_it(called, restore_signals=False, preexec_fn=limited(limit)))


if __name__ == '__main__':
    unittest.main()
