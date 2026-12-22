#!/usr/bin/env python3
"""Gathers changelog.d's entries into CHANGELOG.md's Unreleased section.

    python3 scripts/changelog-gather.py

Each pull request writes its changelog entry as a file of its own, so no two
pull requests edit the same lines (#879):

    changelog.d/<added|changed|fixed>-<name>.md

holding the lines it adds under that heading, as they'll read in
CHANGELOG.md. The name is the issue or pull request it's for, as in
`fixed-872.md`; a second entry for the same one adds a word, `fixed-872-quiet.md`.

This puts each entry at the top of its heading under `## [Unreleased]`, the
largest number first (the newest, as the changelog lists them), adds a
heading that isn't there yet in the order Added, Changed, Fixed, and removes
the files it gathered. Nothing outside Unreleased changes.

It refuses, exit 1, and changes nothing: a file in changelog.d/ named
otherwise (README.md aside), an empty one, or a CHANGELOG.md without an
Unreleased section. See docs/releasing.md: a release gathers first, and
scripts/release-notes.sh refuses a release while an entry is left.
"""

import argparse
import re
import sys
from pathlib import Path

HEADINGS = ('Added', 'Changed', 'Fixed')
NAME = re.compile(r'^(added|changed|fixed)-([0-9]+)(-[a-z0-9-]+)?\.md$')
UNRELEASED = '## [Unreleased]'


class Refused(Exception):
    """Why nothing was gathered."""


def entries(folder):
    """The entries in `folder`, by heading, newest first, and their files."""
    found = {heading: [] for heading in HEADINGS}
    files = []
    for path in sorted(folder.iterdir()) if folder.is_dir() else []:
        if path.name == 'README.md':
            continue
        match = NAME.match(path.name)
        if match is None:
            raise Refused(f'changelog.d/{path.name} is not named <added|changed|fixed>-<number>[-words].md')
        text = path.read_text(encoding='utf-8').strip('\n')
        if not text.strip():
            raise Refused(f'changelog.d/{path.name} is empty')
        found[match.group(1).capitalize()].append(((int(match.group(2)), path.name), text))
        files.append(path)
    newest = {heading: [text for _, text in sorted(items, reverse=True)] for heading, items in found.items()}
    return newest, files


def trimmed(lines):
    """`lines` without blank lines at either end."""
    start, end = 0, len(lines)
    while start < end and not lines[start].strip():
        start += 1
    while end > start and not lines[end - 1].strip():
        end -= 1
    return lines[start:end]


def gathered(changelog, new):
    """`changelog` with the `new` entries under Unreleased's headings."""
    lines = changelog.split('\n')
    if UNRELEASED not in lines:
        raise Refused(f'CHANGELOG.md has no {UNRELEASED} section')
    start = lines.index(UNRELEASED)
    end = next((at for at in range(start + 1, len(lines))
                if lines[at].startswith('## [') or re.match(r'^\[[^]]+\]: ', lines[at])), len(lines))
    # The section as its preamble and its headings, each with its lines.
    preamble, sections, heading = [], {}, None
    for line in lines[start + 1:end]:
        if line.startswith('### '):
            heading = line[4:].strip()
            sections[heading] = []
        elif heading is None:
            preamble.append(line)
        else:
            sections[heading].append(line)
    for name in HEADINGS:
        if new[name]:
            sections[name] = '\n'.join(new[name]).split('\n') + trimmed(sections.get(name, []))
    order = sorted(sections, key=lambda name: HEADINGS.index(name) if name in HEADINGS else len(HEADINGS))
    body = trimmed(preamble)
    out = [UNRELEASED, '']
    if body:
        out += body + ['']
    for name in order:
        out += [f'### {name}', ''] + trimmed(sections[name]) + ['']
    return '\n'.join(lines[:start] + out + lines[end:])


def main(root):
    try:
        new, files = entries(root / 'changelog.d')
        if not files:
            print('Nothing to gather: changelog.d/ has no entries.')
            return 0
        changelog = root / 'CHANGELOG.md'
        changelog.write_text(gathered(changelog.read_text(encoding='utf-8'), new), encoding='utf-8', newline='\n')
    except Refused as why:
        print(f'changelog-gather: {why}; nothing was changed', file=sys.stderr)
        return 1
    for path in files:
        path.unlink()
    print(f'Gathered {len(files)} entries into CHANGELOG.md\'s Unreleased section.')
    return 0


if __name__ == '__main__':
    # Takes no argument: --help says this, and any other is refused (#1274).
    argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter).parse_args()
    sys.exit(main(Path(__file__).resolve().parent.parent))
