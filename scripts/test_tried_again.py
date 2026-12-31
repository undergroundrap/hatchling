"""What fails by a server's fault is tried again, and never twice over what
worked: ci-try.sh for downloads, publish-github-release.sh for the release.

    python3 -m unittest discover -s scripts -p 'test_tried_again.py' -v
"""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parent
FILES = ['SHA256SUMS', 'hatchling-broker', 'hatchling-ui.tar.gz']
# `gh` with GitHub behind it. What's there for a tag is a folder of releases,
# each `<id>` holding a line of draft and files. `answers` says what each call
# to make one does: ok, 500 (nothing made), half (a draft is left), or late
# (it's made whole, and the answer is an error all the same).
GH = '''#!/bin/bash
echo "gh $*" >> "$STATE/calls"
next() { line=$(head -1 "$STATE/$1" 2>/dev/null); sed -i 1d "$STATE/$1" 2>/dev/null; echo "$line"; }
case "$1 $2" in
    "api --paginate")
        [ "$(next lists)" != down ] || { echo "HTTP 502" >&2; exit 1; }
        for release in "$STATE"/there/*; do
            [ -e "$release" ] || continue
            printf '%s\\t%s\\n' "$(basename "$release")" "$(cat "$release")"
        done ;;
    "api --method")
        rm "$STATE/there/${4##*/}" ;;
    "release create")
        shift 8
        files=$(for file in "$@"; do basename "$file"; done | LC_ALL=C sort | tr '\\n' ' ' | sed 's/ $//')
        id=$(($(ls "$STATE/there" | wc -l) + 7))
        case "$(next answers)" in
            500) echo "HTTP 500" >&2; exit 1 ;;
            half) printf 'true\\t%s' "${files%% *}" > "$STATE/there/$id"; exit 1 ;;
            late) printf 'false\\t%s' "$files" > "$STATE/there/$id"; exit 1 ;;
            *) printf 'false\\t%s' "$files" > "$STATE/there/$id" ;;
        esac ;;
    *) echo "not expected: $*" >&2; exit 9 ;;
esac
'''
SLEEP = '#!/bin/sh\necho "sleep $*" >> "$STATE/calls"\n'
# A download that fails its first $FAILS times, with an exit of its own.
FETCH = '#!/bin/bash\necho "fetch $*" >> "$STATE/calls"\n[ "$(grep -c "^fetch" "$STATE/calls")" -gt "$FAILS" ] || exit 7\n'


class Scripted(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.state = Path(scratch.name) / 'state'
        (self.state / 'there').mkdir(parents=True)
        self.bin = Path(scratch.name) / 'bin'
        self.bin.mkdir()
        for name, text in {'gh': GH, 'sleep': SLEEP, 'fetch': FETCH}.items():
            (self.bin / name).write_text(text, encoding='utf-8', newline='\n')
            (self.bin / name).chmod(0o755)
        self.dist = Path(scratch.name) / 'dist'
        self.dist.mkdir()
        for name in FILES:
            (self.dist / name).write_text(name, encoding='utf-8')

    def run_script(self, script, *arguments, fails=0):
        env = {'PATH': os.pathsep.join([str(self.bin), os.environ['PATH']]), 'STATE': self.state.as_posix(),
               'FAILS': str(fails), 'GH_REPO': 'someone/hatchling'}
        return subprocess.run([shutil.which('bash'), (SCRIPTS / script).as_posix(), *arguments], env=env,
                              stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60)

    def calls(self, start):
        log = self.state / 'calls'
        lines = log.read_text(encoding='utf-8').splitlines() if log.exists() else []
        return [line for line in lines if line.startswith(start)]


class DownloadTests(Scripted):
    def test_a_download_that_works_runs_once(self):
        result = self.run_script('ci-try.sh', 'fetch', 'a b', 'c')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls(''), ['fetch a b c'])

    def test_one_that_breaks_off_twice_is_fetched_the_third_time(self):
        result = self.run_script('ci-try.sh', 'fetch', fails=2)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls(''), ['fetch ', 'sleep 10', 'fetch ', 'sleep 20', 'fetch '])

    def test_a_word_that_is_no_command_is_refused_at_once(self):
        self.assertEqual(self.run_script('ci-try.sh', '--again', 'fetch').returncode, 64)
        self.assertEqual(self.calls(''), [])

    def test_one_that_never_works_fails_with_its_own_exit(self):
        result = self.run_script('ci-try.sh', 'fetch', fails=9)
        self.assertEqual(result.returncode, 7)
        self.assertEqual(len(self.calls('fetch')), 3)


class ReleaseTests(Scripted):
    def publish(self, answers=(), lists=()):
        (self.state / 'answers').write_text(''.join(f'{a}\n' for a in answers), encoding='utf-8', newline='\n')
        (self.state / 'lists').write_text(''.join(f'{a}\n' for a in lists), encoding='utf-8', newline='\n')
        return self.run_script('publish-github-release.sh', 'v1.2.3', 'notes.md',
                               *[(self.dist / name).as_posix() for name in FILES])

    def out(self):
        """What's at GitHub now: draft or not, and the files."""
        return sorted(path.read_text(encoding='utf-8') for path in (self.state / 'there').iterdir())

    WHOLE = ['false\t' + ' '.join(FILES)]

    def test_it_is_published_once_with_its_title_and_notes(self):
        result = self.publish()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.out(), self.WHOLE)
        [made] = self.calls('gh release create')
        self.assertIn('v1.2.3 --verify-tag --title Hatchling 1.2.3 --notes-file notes.md', made)
        self.assertEqual(self.calls('sleep'), [])

    def test_githubs_own_error_is_tried_again(self):
        result = self.publish(['500', '500', 'ok'])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.out(), self.WHOLE)
        self.assertEqual(self.calls('sleep'), ['sleep 20', 'sleep 40'])

    def test_a_draft_left_halfway_is_deleted_before_the_next_try(self):
        result = self.publish(['half', 'ok'])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.out(), self.WHOLE)

    def test_one_that_is_out_whatever_the_answer_was_isnt_made_twice(self):
        result = self.publish(['late', 'ok'])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.out(), self.WHOLE)
        self.assertEqual(len(self.calls('gh release create')), 1)

    def test_the_last_trys_release_counts_too(self):
        result = self.publish(['500', '500', 'late'])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.out(), self.WHOLE)

    def test_one_out_with_other_files_stops_it_and_stays(self):
        (self.state / 'there' / '3').write_text('false\tSHA256SUMS', encoding='utf-8')
        result = self.publish()
        self.assertEqual(result.returncode, 1)
        self.assertIn('with other files', result.stderr)
        self.assertEqual(self.out(), ['false\tSHA256SUMS'])
        self.assertEqual(self.calls('gh release create'), [])

    def test_nothing_is_published_while_github_cant_say_what_is_there(self):
        result = self.publish(['ok'], ['down', 'down', 'down', 'down'])
        self.assertEqual(result.returncode, 1)
        self.assertEqual(self.calls('gh release create'), [])
        result = self.publish(['ok'], ['down', ''])
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_three_failures_are_a_failure_and_leave_nothing(self):
        result = self.publish(['500', '500', 'half'])
        self.assertEqual(result.returncode, 1)
        self.assertEqual(self.out(), [])


if __name__ == '__main__':
    unittest.main()
