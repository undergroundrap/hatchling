"""ci-apt-update.sh sets aside the package lists CI doesn't use, and tries the
update again when it fails (#1279).

    python3 -m unittest discover -s scripts -p 'test_ci_apt_update.py' -v
"""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parent / 'ci-apt-update.sh'
MICROSOFT = 'deb [arch=amd64] https://packages.microsoft.com/ubuntu/26.04/prod resolute main\n'
UBUNTU = 'Types: deb\nURIs: http://archive.ubuntu.com/ubuntu/\nSuites: resolute\nComponents: main\n'
# `apt-get` as it was on the runner: a list in use that names Microsoft's
# server fails the update, and so do the first $FAILS tries.
APT_GET = '''#!/bin/sh
echo "apt-get $*" >> "$CALLS"
grep -q packages.microsoft.com "$CI_APT_DIR"/sources.list.d/*.list "$CI_APT_DIR"/sources.list.d/*.sources && exit 100
[ "$(grep -c '^apt-get' "$CALLS")" -gt "$FAILS" ] || exit 100
'''
STAND_INS = {
    'apt-get': APT_GET,
    'sudo': '#!/bin/sh\necho "sudo $*" >> "$CALLS"\nexec "$@"\n',
    'timeout': '#!/bin/sh\nshift 3\nexec "$@"\n',
    'sleep': '#!/bin/sh\necho "sleep $*" >> "$CALLS"\n',
}


class UpdateTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.apt = Path(scratch.name) / 'apt'
        self.lists = self.apt / 'sources.list.d'
        self.lists.mkdir(parents=True)
        (self.apt / 'apt.conf.d').mkdir()
        (self.lists / 'ubuntu.sources').write_text(UBUNTU, encoding='utf-8')
        self.calls = Path(scratch.name) / 'calls'
        self.bin = Path(scratch.name) / 'bin'
        self.bin.mkdir()
        for name, text in STAND_INS.items():
            (self.bin / name).write_text(text, encoding='utf-8', newline='\n')
            (self.bin / name).chmod(0o755)

    def update(self, fails=0):
        """Runs the script, its first `fails` updates failing: its result,
        and the programs it called."""
        env = {'PATH': os.pathsep.join([str(self.bin), os.environ['PATH']]), 'CI_APT_DIR': self.apt.as_posix(),
               'CALLS': self.calls.as_posix(), 'FAILS': str(fails)}
        result = subprocess.run([shutil.which('bash'), str(SCRIPT)], env=env, stdin=subprocess.DEVNULL,
                                capture_output=True, text=True, timeout=30)
        return result, self.calls.read_text(encoding='utf-8').splitlines()

    def test_a_list_of_microsofts_is_set_aside_whatever_its_name_and_the_rest_kept(self):
        (self.lists / 'microsoft-prod.list').write_text(MICROSOFT, encoding='utf-8')
        (self.lists / 'azure-cli.sources').write_text(
            'Types: deb\nURIs: https://packages.microsoft.com/repos/azure-cli/\n', encoding='utf-8')
        result, calls = self.update()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(sorted(path.name for path in self.lists.iterdir()),
                         ['azure-cli.sources.disabled', 'microsoft-prod.list.disabled', 'ubuntu.sources'])
        # One update did it, stopped by root's own `timeout` if it hangs.
        self.assertEqual([call for call in calls if 'apt-get' in call],
                         ['sudo timeout -k 10 150 apt-get update', 'apt-get update'])
        self.assertIn('Acquire::Retries "3";', (self.apt / 'apt.conf.d' / '90hatchling-ci').read_text(encoding='utf-8'))

    def test_a_runner_without_microsofts_list_is_updated_as_it_is(self):
        result, _ = self.update()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([path.name for path in self.lists.iterdir()], ['ubuntu.sources'])

    def test_an_update_that_fails_is_tried_three_times_and_no_more(self):
        for fails, tries, status in ((1, 2, 0), (2, 3, 0), (3, 3, 1)):
            with self.subTest(fails=fails):
                self.calls.unlink(missing_ok=True)
                result, calls = self.update(fails)
                self.assertEqual((calls.count('apt-get update'), result.returncode), (tries, status), result.stderr)
                # It waits between two tries, not after the last.
                self.assertEqual(calls.count('sleep 5'), tries - 1)


if __name__ == '__main__':
    unittest.main()
