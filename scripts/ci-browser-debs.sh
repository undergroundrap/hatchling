#!/usr/bin/env bash
# Installs the system packages Playwright's browsers need, from the .deb
# files an earlier run of this runner image kept, and keeps what it fetched
# for the next (#990).
#
# usage: ci-browser-debs.sh <python with playwright> <browser>...
#
# The Ubuntu mirror has served these at a crawl (a 7.8 MB font in 3.5
# minutes), and the step ran out of time. So:
# - The files the cache step restored into $BROWSER_DEBS go where apt looks
#   first. apt checks a kept file against the hash its signed index gives,
#   and fetches any that doesn't match, so a file there can't install a
#   package the index doesn't name, or another version.
# - Each try is bounded, and one that didn't finish is tried again. apt
#   resumes what it had, and tries a broken download again itself.
# - What apt fetched goes into $BROWSER_DEBS, for the cache step to save.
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

for attempt in 1 2; do
    if timeout -k 10 600 "$python" -m playwright install-deps "$@"; then
        break
    fi
    if [ "$attempt" = 2 ]; then
        exit 1
    fi
    echo "the browser's packages weren't in within 10 minutes; trying again"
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
