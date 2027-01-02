"""What fails by a server's fault is tried again, and never twice over what
worked: ci-try.sh for downloads, publish-github-release.sh for the release.

    python3 -m unittest discover -s scripts -p 'test_tried_again.py' -v
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parent
FILES = ['SHA256SUMS', 'hatchling-broker', 'hatchling-ui.tar.gz']
# `gh` with GitHub behind it. What's there is a folder of releases, each
# `<id>` a line of GitHub's JSON, given out two to a page. `answers` says what each call
# to make one does: ok, 500 (nothing made), half (a draft is left), or late
# (it's made whole, and the answer is an error all the same).
GH = '''#!/bin/bash
echo "gh $*" >> "$STATE/calls"
next() { line=$(head -1 "$STATE/$1" 2>/dev/null); sed -i 1d "$STATE/$1" 2>/dev/null; echo "$line"; }
case "$1 $2" in
    "api --paginate")
        [ "$(next lists)" != down ] || { echo "HTTP 502" >&2; exit 1; }
        set -- "$STATE"/there/*
        [ -e "$1" ] || { echo '[]'; exit; }
        while [ $# -gt 0 ]; do
            printf '[%s%s]\\n' "$(cat "$1")" "${2:+,$(cat "$2")}"
            shift; [ $# = 0 ] || shift
        done ;;
    "api --method")
        rm "$STATE/there/${4##*/}" ;;
    "release create")
        shift 8
        id=$(($(ls "$STATE/there" | wc -l) + 70))
        made() {
            local draft=$1 state=uploaded files= file; shift
            for file in "$@"; do
                sum=$(sha256sum < "$file")
                files+="${files:+,}{\\"name\\":\\"$(basename "$file")\\",\\"state\\":\\"$state\\",\\"digest\\":\\"sha256:${sum%% *}\\"}"
                [ "$draft" = false ] || state=starter
            done
            printf '{"id":%s,"tag_name":"v1.2.3","draft":%s,"author":{"login":"github-actions[bot]"},"assets":[%s]}' "$id" "$draft" "$files" > "$STATE/there/$id"
        }
        case "$(next answers)" in
            500) echo "HTTP 500" >&2; exit 1 ;;
            half) made true "$@"; exit 1 ;;
            person) made true "$@"; sed -i 's/github-actions\\[bot\\]/somebody/' "$STATE/there/$id"; exit 1 ;;
            late) made false "$@"; exit 1 ;;
            *) made false "$@" ;;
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
        python = f'#!/bin/sh\nexec "{Path(sys.executable).as_posix()}" "$@"\n'
        for name, text in {'gh': GH, 'sleep': SLEEP, 'fetch': FETCH, 'python3': python}.items():
            (self.bin / name).write_text(text, encoding='utf-8', newline='\n')
            (self.bin / name).chmod(0o755)
        self.dist = Path(scratch.name) / 'dist'
        self.dist.mkdir()
        for name in FILES:
            (self.dist / name).write_text(name, encoding='utf-8')

    def run_script(self, script, *arguments, fails=0):
        # On Windows a program without SystemDrive makes a folder of that name where it stands.
        env = {name: os.environ[name] for name in ('SystemDrive', 'SystemRoot') if name in os.environ}
        env |= {'PATH': os.pathsep.join([str(self.bin), os.environ['PATH']]), 'STATE': self.state.as_posix(),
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
        """What's at GitHub now: each release's tag, whether it's a draft, and the files that came whole."""
        found = [json.loads(path.read_text(encoding='utf-8')) for path in sorted((self.state / 'there').iterdir())]
        return [(one['tag_name'], one['draft'], [file['name'] for file in one['assets'] if file['state'] == 'uploaded'])
                for one in found]

    def put(self, number, tag, draft, files, state='uploaded', author='somebody', says=None):
        """A release that was there before. Each file says its own name, or what `says` has for it."""
        says = says or {}
        assets = [{'name': name, 'state': state, 'digest': 'sha256:' + hashlib.sha256(says.get(name, name).encode()).hexdigest()}
                  for name in files]
        (self.state / 'there' / str(number)).write_text(
            json.dumps({'id': number, 'tag_name': tag, 'draft': draft, 'author': {'login': author}, 'assets': assets}), encoding='utf-8')

    WHOLE = [('v1.2.3', False, FILES)]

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
        self.put(13, 'v1.2.3', False, ['SHA256SUMS'])
        result = self.publish()
        self.assertEqual(result.returncode, 1)
        self.assertIn('with other files', result.stderr)
        self.assertEqual(self.out(), [('v1.2.3', False, ['SHA256SUMS'])])
        self.assertEqual(self.calls('gh release create'), [])

    def test_one_out_with_these_files_is_done(self):
        self.put(13, 'v1.2.3', False, FILES)
        result = self.publish()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls('gh release create'), [])

    def test_one_out_with_the_same_names_and_another_file_isnt_done(self):
        self.put(13, 'v1.2.3', False, FILES, says={'hatchling-broker': 'another program'})
        result = self.publish()
        self.assertEqual(result.returncode, 1)
        self.assertIn(' of: ' + ' '.join(FILES) + '\n', result.stderr)
        self.assertEqual(self.calls('gh release create'), [])

    def test_one_of_whose_files_github_tells_no_sum_isnt_done(self):
        self.put(13, 'v1.2.3', False, FILES)
        there = self.state / 'there' / '13'
        told = json.loads(there.read_text(encoding='utf-8'))
        told['assets'][0]['digest'] = None
        there.write_text(json.dumps(told), encoding='utf-8')
        self.assertEqual(self.publish().returncode, 1)
        self.assertEqual(self.calls('gh release create'), [])

    def test_one_whose_files_didnt_all_arrive_isnt_whole(self):
        self.put(13, 'v1.2.3', False, FILES, 'starter')
        self.assertEqual(self.publish().returncode, 1)
        self.assertEqual(self.calls('gh release create'), [])

    def test_a_draft_somebody_wrote_before_stops_it_and_stays(self):
        self.put(13, 'v1.2.3', True, [])
        result = self.publish()
        self.assertEqual(result.returncode, 1)
        self.assertIn('has a draft somebody made', result.stderr)
        self.assertEqual(self.out(), [('v1.2.3', True, [])])
        self.assertEqual(self.calls('gh release create'), [])

    def test_a_draft_somebody_makes_between_two_tries_stays_too(self):
        result = self.publish(['person', 'ok'])
        self.assertEqual(result.returncode, 1)
        self.assertEqual([one[:2] for one in self.out()], [('v1.2.3', True)])
        self.assertEqual(len(self.calls('gh release create')), 1)

    def test_the_draft_an_earlier_run_left_is_no_hindrance(self):
        self.put(13, 'v1.2.3', True, FILES[:1], author='github-actions[bot]')
        result = self.publish()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.out(), self.WHOLE)

    def test_other_versions_releases_and_drafts_are_left_alone(self):
        others = [(11, 'v1.2.2', False, FILES), (12, 'v1.2.4', True, []), (13, 'v1.2.30', True, []), (14, 'v1.2', False, [])]
        for one in others:
            self.put(*one)
        result = self.publish(['half', 'ok'])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.out(), [one[1:] for one in others] + self.WHOLE)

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
