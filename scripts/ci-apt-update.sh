#!/usr/bin/env bash
# Brings apt's package lists up to date on a CI runner, before a job
# installs anything (#1279). Every job calls this, never a plain
# `apt-get update`: `hatchling-dev audit` refuses one in a workflow.
#
#   bash scripts/ci-apt-update.sh
#
# - The runner's image lists Microsoft's packages, which nothing here
#   installs. Their server sometimes answers 403, which fails the whole
#   update (#761), so each list that names it is set aside, by a name apt
#   passes over.
# - A try is stopped after 240 s, and one that failed is tried again, once:
#   just over 8 minutes at most. A step with a limit of its own has 15, so the
#   install after it has time left.
# - A download that fails, in an install after it too, is tried again by apt.
set -euo pipefail
case "$*" in
    "") ;;
    -h | --help) sed -n '2,/^set -euo/{/^#/s/^# \{0,1\}//p}' "$0"; exit 0 ;;
    *) echo "usage: $0 (no arguments; --help says what it does)" >&2; exit 64 ;;
esac
# Another folder than apt's own is for the tests.
apt=${CI_APT_DIR:-/etc/apt}

for list in "$apt"/sources.list.d/*.list "$apt"/sources.list.d/*.sources; do
    if grep -qs 'packages\.microsoft\.com' "$list"; then
        echo "not used here, so set aside: $list"
        sudo mv -- "$list" "$list.disabled"
    fi
done
sudo tee "$apt/apt.conf.d/90hatchling-ci" > /dev/null <<'CONF'
Acquire::Retries "3";
Acquire::http::Timeout "30";
Acquire::https::Timeout "30";
CONF

for attempt in 1 2; do
    # The limit is inside sudo: outside it, it's the runner's, which can't
    # stop a program of root's.
    if sudo timeout -k 10 240 apt-get update; then
        exit 0
    fi
    echo "apt-get update failed, or took too long (try $attempt of 2)" >&2
    [ "$attempt" = 2 ] || sleep 5
done
exit 1
