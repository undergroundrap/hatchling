import difflib
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

scripts = Path(__file__).resolve().parent
gather = scripts / 'changelog-gather.py'

CHANGELOG = '''# Changelog

Intro.

## [Unreleased]

### Added

- **Older addition.**
  - Its detail.

- **Another.**

### Fixed

- **Older fix.**

## [1.2.0] - 2026-11-01

### Fixed

- Released.

[Unreleased]: https://example.com/compare/v1.2.0...HEAD
'''


def run(changelog, entries, script=gather, args=()):
    """Runs `script` in a scratch tree holding `changelog` and `entries`
    ({name: text}); what it printed, and the tree after."""
    with tempfile.TemporaryDirectory() as root:
        root = Path(root)
        (root / 'scripts').mkdir()
        shutil.copy(script, root / 'scripts' / script.name)
        (root / 'CHANGELOG.md').write_text(changelog, encoding='utf-8')
        folder = root / 'changelog.d'
        folder.mkdir()
        (folder / 'README.md').write_text('How to write an entry.\n', encoding='utf-8')
        for name, text in entries.items():
            (folder / name).write_text(text, encoding='utf-8')
        command = ['python3' if script.suffix == '.py' else 'bash', str(root / 'scripts' / script.name), *args]
        result = subprocess.run(command, capture_output=True, text=True, timeout=10)
        after = (root / 'CHANGELOG.md').read_text(encoding='utf-8')
        left = sorted(path.name for path in folder.iterdir())
        return result, after, left


class GatherTests(unittest.TestCase):
    def test_each_entry_goes_to_the_top_of_its_heading_newest_first(self):
        result, after, left = run(CHANGELOG, {
            'fixed-872.md': '- **A model that thinks without end is stopped.**\n',
            'fixed-878.md': '- **Stopped, not out of steps.**\n',
            'added-881.md': '- **The chat says when the model is quiet.**\n  - Once.\n',
        })
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('Gathered 3 entries', result.stdout)
        self.assertEqual(left, ['README.md'], 'the gathered files are removed, the README kept')
        self.assertEqual(after, CHANGELOG
                         .replace('### Added\n\n', '### Added\n\n- **The chat says when the model is quiet.**\n  - Once.\n')
                         .replace('### Fixed\n\n- **Older fix.**',
                                  '### Fixed\n\n- **Stopped, not out of steps.**\n- **A model that thinks without end is stopped.**\n- **Older fix.**'))

    def test_a_heading_not_there_yet_is_added_in_order(self):
        result, after, _ = run(CHANGELOG, {'changed-900.md': '- **Changed.**'})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('### Added\n\n- **Older addition.**\n  - Its detail.\n\n- **Another.**\n\n'
                      '### Changed\n\n- **Changed.**\n\n### Fixed\n\n- **Older fix.**\n\n## [1.2.0]', after)
        bare = CHANGELOG.replace('### Added\n\n- **Older addition.**\n  - Its detail.\n\n- **Another.**\n\n', '') \
            .replace('### Fixed\n\n- **Older fix.**\n\n', '')
        result, after, _ = run(bare, {'fixed-901.md': '- **Fixed.**\n'})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('## [Unreleased]\n\n### Fixed\n\n- **Fixed.**\n\n## [1.2.0] - 2026-11-01\n\n### Fixed\n\n- Released.\n', after)

    def test_released_sections_and_the_links_are_untouched(self):
        _, after, _ = run(CHANGELOG, {'fixed-1.md': '- x'})
        self.assertTrue(after.endswith(CHANGELOG[CHANGELOG.index('## [1.2.0]'):]))
        self.assertTrue(after.startswith('# Changelog\n\nIntro.\n\n## [Unreleased]\n'))

    def test_the_real_changelog_only_gains_the_entry(self):
        real = (scripts.parent / 'CHANGELOG.md').read_text(encoding='utf-8')
        result, after, _ = run(real, {'fixed-99999.md': '- **A gathered entry.**\n'})
        self.assertEqual(result.returncode, 0, result.stderr)
        changed = [line for line in difflib.unified_diff(real.split('\n'), after.split('\n'), lineterm='', n=0)
                   if line[:1] in '+-' and not line.startswith(('+++', '---'))]
        # Just after a release Unreleased has no headings, so its first entry brings one.
        unreleased = real[real.index('## [Unreleased]'):real.index('## [', real.index('## [Unreleased]') + 1)]
        heading = [] if '### Fixed' in unreleased else ['+### Fixed']
        self.assertEqual([line for line in changed if line != '+'], heading + ['+- **A gathered entry.**'])

    def test_nothing_to_gather_changes_nothing(self):
        result, after, left = run(CHANGELOG, {})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('Nothing to gather', result.stdout)
        self.assertEqual(after, CHANGELOG)
        self.assertEqual(left, ['README.md'])

    def test_a_badly_named_or_empty_entry_is_refused_and_nothing_changes(self):
        for name, text, reason in (
            ('fix-872.md', '- x', 'not named'),
            ('fixed-872.txt', '- x', 'not named'),
            ('fixed-abc.md', '- x', 'not named'),
            ('Fixed-872.md', '- x', 'not named'),
            ('fixed-872.md', '\n  \n', 'empty'),
        ):
            with self.subTest(name=name):
                result, after, left = run(CHANGELOG, {'fixed-1.md': '- kept', name: text})
                self.assertEqual(result.returncode, 1)
                self.assertIn(reason, result.stderr)
                self.assertIn('nothing was changed', result.stderr)
                self.assertEqual(after, CHANGELOG)
                self.assertIn('fixed-1.md', left)
        result, after, left = run(CHANGELOG.replace('## [Unreleased]', '## [Next]'), {'fixed-1.md': '- x'})
        self.assertEqual(result.returncode, 1)
        self.assertIn('no ## [Unreleased]', result.stderr)
        self.assertIn('fixed-1.md', left)

    def test_a_word_after_the_number_is_allowed_and_ordered_by_number(self):
        result, after, _ = run(CHANGELOG, {
            'fixed-872-quiet.md': '- **Quiet.**',
            'fixed-872.md': '- **Bound.**',
            'fixed-90.md': '- **Older.**',
        })
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('### Fixed\n\n- **Bound.**\n- **Quiet.**\n- **Older.**\n- **Older fix.**', after)


class ReleaseNotesRefuseUngatheredTests(unittest.TestCase):
    RELEASED = CHANGELOG

    def test_a_version_isnt_released_while_an_entry_is_left(self):
        notes = scripts / 'release-notes.sh'
        result, _, _ = run(self.RELEASED, {'fixed-872.md': '- x'}, script=notes, args=('1.2.0',))
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, '')
        self.assertIn('changelog.d/fixed-872.md', result.stderr)
        result, _, _ = run(self.RELEASED, {}, script=notes, args=('1.2.0',))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, '### Fixed\n\n- Released.\n')
        # The newest release's notes, read again later, aren't held up by
        # what's waiting for the next one.
        result, _, _ = run(self.RELEASED, {'fixed-872.md': '- x'}, script=notes, args=('--latest',))
        self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == '__main__':
    unittest.main()
