#!/usr/bin/env bash
# Publishes a version's GitHub release: its notes and all its files, for a tag
# that's already pushed. The release workflow runs it; see docs/releasing.md.
#
#   GH_REPO=<owner>/<name> scripts/publish-github-release.sh vX.Y.Z <notes file> <file>...
#
# GitHub sometimes answers with an error of its own (v0.14.0's first try got
# HTTP 500), so it's tried three times, 20 and 40 seconds apart. Before each
# try it looks at what's there for the tag:
# - a draft the workflow's own account made, left by a failed try with only part
#   of the files, is deleted;
# - a draft a person made stops it, whenever it was made;
# - a release that's out with every file, each with the SHA-256 it has here, is
#   done, whatever GitHub answered;
# - one that's out with other files stops it, for a person to look at.
# When GitHub can't say what's there, that try doesn't publish.
set -euo pipefail
case "${1:-}" in
    -h | --help) sed -n '2,/^set -euo/{/^#/s/^# \{0,1\}//p}' "$0"; exit 0 ;;
esac
[ "$#" -ge 3 ] || { echo "usage: $0 vX.Y.Z <notes file> <file>... (--help says what it does)" >&2; exit 64; }
tag=$1 notes=$2
shift 2
: "${GH_REPO:?the repository, as owner/name}"
wanted=$(for file in "$@"; do
    sum=$(sha256sum < "$file")
    printf '%s:sha256:%s\n' "$(basename -- "$file")" "${sum%% *}"
done | LC_ALL=C sort)

# What GitHub has for the tag, a line each: its id, whether it's out, a draft of
# the workflow's own or a person's, and the files that came whole, each with the
# SHA-256 GitHub tells of it. Drafts are only in the list of all releases.
# Each page is a list of its own, one after another.
there() {
    gh api --paginate "repos/$GH_REPO/releases?per_page=100" | python3 -I -c '
import json, sys
text, at = sys.stdin.read().strip(), 0
while at < len(text):
    page, at = json.JSONDecoder().raw_decode(text, at)
    at += len(text[at:]) - len(text[at:].lstrip())
    for release in page:
        if release["tag_name"] == sys.argv[1]:
            whole = sorted(file["name"] + ":" + (file.get("digest") or "") for file in release["assets"] if file["state"] == "uploaded")
            stands = "out"
            if release["draft"]:
                stands = "own" if release["author"]["login"] == "github-actions[bot]" else "person"
            print(release["id"], stands, " ".join(whole), sep="\t")
' "$tag"
}

# Exit 0: the release is out and whole. 1: nothing of it is left, so it may be
# made. 2: GitHub didn't say, or didn't delete. 3: a person has to look.
settled() {
    local found id stands files
    found=$(there) || return 2
    while IFS=$'\t' read -r id stands files; do
        [ -n "$id" ] || continue
        if [ "$stands" = person ]; then
            echo "$tag has a draft somebody made: publish it, or delete it and run this again" >&2
            return 3
        elif [ "$stands" = own ]; then
            echo "deleting the draft a failed try left" >&2
            gh api --method DELETE "repos/$GH_REPO/releases/$id" > /dev/null || return 2
        elif [ "$(tr ' ' '\n' <<< "$files" | LC_ALL=C sort)" = "$wanted" ]; then
            return 0
        else
            echo "$tag is out already, with other files than these, or none GitHub tells the SHA-256 of: $(sed -E 's/:(sha256:[0-9a-f]*)?( |$)/\2/g' <<< "$files")" >&2
            return 3
        fi
    done <<< "$found"
    return 1
}

for attempt in 1 2 3; do
    [ "$attempt" = 1 ] || sleep "$(((attempt - 1) * 20))"
    state=0
    settled || state=$?
    case $state in
        0) echo "$tag is out, with its $# files"; exit 0 ;;
        1) ;;
        3) exit 1 ;;
        *) echo "GitHub didn't say what's there for $tag (try $attempt of 3)" >&2; continue ;;
    esac
    if gh release create "$tag" --verify-tag --title "Hatchling ${tag#v}" --notes-file "$notes" "$@"; then
        exit 0
    fi
    echo "publishing $tag failed (try $attempt of 3)" >&2
done
# The last try may have worked, whatever it was told.
state=0
settled || state=$?
[ "$state" = 0 ] || exit 1
echo "$tag is out, with its $# files"
