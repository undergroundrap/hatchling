#!/usr/bin/env bash
# Prints a version's release notes: its section of CHANGELOG.md, without the
# heading. A long section opens with `### In short`, and then that part is its
# notes, with a link to the rest. See docs/releasing.md.
#
#   scripts/release-notes.sh X.Y.Z    # the version's notes
#   scripts/release-notes.sh --latest # the newest released version's
#
# Refuses, exit 1, when the section is missing, isn't headed
# `## [X.Y.Z] - YYYY-MM-DD` (still Unreleased, say), or is empty: a release
# without its notes would ship. Refuses a version's notes, too, while
# changelog.d/ holds an entry not yet gathered into CHANGELOG.md
# (scripts/changelog-gather.py): its release would ship without it (#879). And
# refuses notes longer than GitHub takes, which the release would otherwise
# find out at its last step (#1072).
set -euo pipefail
cd "$(dirname "$0")/.."

case "${1:-}" in
  --latest)
    version=$(sed -n 's/^## \[\([0-9][^]]*\)\] - .*/\1/p' CHANGELOG.md | head -1)
    [ -n "$version" ] || { echo "CHANGELOG.md has no released version" >&2; exit 1; } ;;
  [0-9]*) version=$1 ;;
  *) echo "usage: scripts/release-notes.sh X.Y.Z | --latest" >&2; exit 64 ;;
esac

# Every entry gathered: one left in changelog.d/ isn't in any notes.
if [ "${1:-}" != --latest ] && [ -d changelog.d ]; then
  left=$(find changelog.d -maxdepth 1 -type f -name '*.md' ! -name README.md 2>/dev/null | sort | xargs)
  [ -z "$left" ] || { echo "changelog.d/ still has entries: $left. Gather them first: python3 scripts/changelog-gather.py" >&2; exit 1; }
fi

# The heading, exactly once, with the version's date. A dot in the version
# is a dot.
pattern="^## \[${version//./\\.}\]"
headings=$(grep -c "$pattern" CHANGELOG.md || true)
[ "$headings" = 1 ] || { echo "CHANGELOG.md has $headings sections for $version, not 1" >&2; exit 1; }
grep -qE "$pattern - [0-9]{4}-[0-9]{2}-[0-9]{2}\$" CHANGELOG.md \
  || { echo "CHANGELOG.md's $version heading isn't \`## [$version] - YYYY-MM-DD\`" >&2; exit 1; }

# Its body: up to the next section, or the compare links at the bottom,
# with the blank lines at either end trimmed.
notes=$(awk -v heading="## [$version]" '
  index($0, heading) == 1 { inside = 1; next }
  inside && (/^## \[/ || /^\[[^]]+\]: /) { exit }
  inside { print }
' CHANGELOG.md | sed -e '/./,$!d' | tac | sed -e '/./,$!d' | tac)
[ -n "$notes" ] || { echo "CHANGELOG.md's $version section is empty" >&2; exit 1; }

# The short part, up to the next heading, trimmed as above.
case $notes in
  '### In short' | '### In short'$'\n'*)
    notes=$(awk 'NR == 1 { next } /^### / { done = 1 } !done { print }' <<< "$notes" | sed -e '/./,$!d' | tac | sed -e '/./,$!d' | tac)
    [ -n "$notes" ] || { echo "CHANGELOG.md's $version section says nothing under In short" >&2; exit 1; }
    notes+=$'\n\n'"**Everything that changed:** [the changelog](https://github.com/undergroundrap/hatchling/blob/v$version/CHANGELOG.md)" ;;
esac

# GitHub's limit for a release's notes. Bytes are never fewer than characters.
size=$(printf '%s\n' "$notes" | wc -c)
[ "$size" -le 125000 ] || { echo "$version's notes are $size bytes, and GitHub takes 125,000 characters: open its section with ### In short" >&2; exit 1; }
printf '%s\n' "$notes"
