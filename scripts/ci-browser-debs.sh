#!/usr/bin/env bash
# Installs the system packages Playwright's browsers need, from the .deb
# files an earlier run of this runner image kept, and keeps what it fetched
# for the next (#990).
#
# usage: ci-browser-debs.sh <python with playwright> <browser>...
#
# The Ubuntu mirror has served these at a crawl (35 MB at about 40 KB/s),
# and the step ran out of time. So:
# - The files the cache step restored into $BROWSER_DEBS go where apt looks
#   first. apt checks a kept file against the hash its signed index gives,
#   and fetches any that doesn't match, so a file there can't install a
#   package the index doesn't name, or another version.
# - The fonts for other scripts aren't installed: 28 of the 35 MB, and no
#   test renders CJK, Thai or the X fonts. Latin and emoji are the image's
#   own (fonts-liberation, fonts-noto-color-emoji), kept in the list in case
#   an image lacks them.
# - Each try is bounded, and one that didn't finish is tried again. apt
#   resumes what it had, and tries a broken download again itself.
# - What apt fetched goes into $BROWSER_DEBS, and BROWSER_DEBS_FETCHED says
#   how many, for the save step.
set -euo pipefail
python=$1
shift
debs=${BROWSER_DEBS:-$RUNNER_TEMP/browser-debs}
archives=/var/cache/apt/archives

# The runner image's Microsoft apt source is unused here and sometimes
# answers 403, which fails apt's update (#761).
sudo find /etc/apt/sources.list.d -maxdepth 1 -name 'microsoft*' -print -delete
sudo tee /etc/apt/apt.conf.d/90hatchling-ci > /dev/null <<'EOF'
APT::Keep-Downloaded-Packages "true";
Binary::apt::APT::Keep-Downloaded-Packages "true";
Acquire::Retries "3";
Acquire::http::Timeout "30";
Acquire::https::Timeout "30";
EOF

mkdir -p "$debs"
shopt -s nullglob
kept=("$debs"/*.deb)
echo "${#kept[@]} packages kept from an earlier run"
if [ "${#kept[@]}" -gt 0 ]; then
    sudo cp -- "${kept[@]}" "$archives/"
fi

# What Playwright says is missing: an indented package name a line, after
# a "Missing system dependencies" line. Nothing missing prints no list.
# It exits 1 when anything is missing, so its list, not its status, is
# what's read: a list that names nothing runs the full install.
set +e
listing=$("$python" -m playwright install-deps --dry-run "$@" 2>&1)
dry=$?
set -e
echo "$listing"
echo "Playwright's dry run exited $dry"
missing=$(echo "$listing" | sed -n 's/^  \([a-z0-9][a-z0-9.+-]*\)$/\1/p')
wanted=$(echo "$missing" | grep -Ev '^(fonts-|xfonts-)' || true)
for keep in fonts-liberation fonts-noto-color-emoji; do
    if echo "$missing" | grep -qx "$keep"; then
        wanted="$wanted"$'\n'"$keep"
    fi
done
if [ -z "$missing" ]; then
    # Nothing named: all present, or a listing this script can't read.
    # Playwright's own install is then quick or right, so it decides.
    install=("$python" -m playwright install-deps "$@")
elif [ -z "$(echo "$wanted" | tr -d '[:space:]')" ]; then
    # Only fonts were missing.
    install=(true)
else
    # shellcheck disable=SC2086 # one package a word
    install=(sudo apt-get install -y --no-install-recommends $wanted)
fi

for attempt in 1 2; do
    if timeout -k 10 300 sudo apt-get update && timeout -k 10 600 "${install[@]}"; then
        break
    fi
    if [ "$attempt" = 2 ]; then
        exit 1
    fi
    echo "the browser's packages weren't in in time; trying again"
    # A try stopped while dpkg ran leaves it to be finished first.
    sudo dpkg --configure -a || true
done

fetched=0
for deb in "$archives"/*.deb; do
    if [ ! -e "$debs/${deb##*/}" ]; then
        cp -- "$deb" "$debs/"
        fetched=$((fetched + 1))
    fi
done
echo "$fetched packages fetched from the mirror"
echo "BROWSER_DEBS_FETCHED=$fetched" >> "$GITHUB_ENV"
