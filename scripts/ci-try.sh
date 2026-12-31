#!/usr/bin/env bash
# Runs a command that fetches something on a CI runner, and runs it again when
# it fails: a server that breaks a download off midway isn't a fault of what's
# being checked. Three tries, 10 and 20 seconds apart. Only for a command that
# may run twice, such as `pip install`; never for a test, whose failure counts.
#
#   bash scripts/ci-try.sh <command> [argument...]
set -euo pipefail
case "${1:-}" in
    -h | --help) sed -n '2,/^set -euo/{/^#/s/^# \{0,1\}//p}' "$0"; exit 0 ;;
    "" | -*) echo "usage: $0 <command> [argument...] (--help says what it does)" >&2; exit 64 ;;
esac
for attempt in 1 2 3; do
    status=0
    "$@" || status=$?
    [ "$status" != 0 ] || exit 0
    echo "failed with exit $status (try $attempt of 3): $*" >&2
    [ "$attempt" = 3 ] || sleep "${attempt}0"
done
exit "$status"
