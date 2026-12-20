#!/bin/bash
# A whole call, in the app (WO-049): a root broker, the cells that hear and
# speak with their real models, a scripted model, the app's host, and
# scripts/call_end_to_end.py, which talks to the agent through the browser's
# microphone. Afterwards, nothing the size of the call's sound may have been
# written anywhere.
#
# Usage, as root, in a disposable PID namespace, from the clone:
#   scripts/call_end_to_end.sh <app-python> <logs> <hatchling-speech> <cgroup>
# <app-python> is a Python with Playwright; <cgroup> is one that's delegated.
# The speech models are where `hatchling-broker voice on` puts them, the other
# binaries in /usr/local/bin, the app is built in frontend/dist, and the users
# exist.
set -euo pipefail
[ "$(id -u)" = 0 ] || { echo "run as root"; exit 64; }
[ $# = 4 ] || { echo "usage: $0 <app-python> <logs> <hatchling-speech> <cgroup>"; exit 64; }
app_python=$1 logs=$2
mkdir -p "$logs"

home=$(mktemp -d /var/tmp/hatchling-call-e2e.XXXXXX)
# The browser's own files, and what's said into it.
page=$(mktemp -d /var/tmp/hatchling-call-page.XXXXXX)
broker=
host=
model=
cleanup() {
  for pid in "$host" "$broker" "$model"; do
    [ -n "$pid" ] && kill "$pid" 2> /dev/null || true
  done
  wait 2> /dev/null || true
  rm -rf -- "$home" "$page"
}
trap cleanup EXIT
# Searchable, not readable: the vault keeper's user reaches the vault inside.
chmod 711 "$home"
mkdir -p -m 700 "$home"/{sock,vault,schedules,conversation,artifacts}
export HATCHLING_BROKER_SOCKET=$home/sock/broker.sock
export HATCHLING_AGENT_UID
HATCHLING_AGENT_UID=$(id -u hatchling-cell)
export HATCHLING_CELL_UID_BASE=$HATCHLING_AGENT_UID
export HATCHLING_AGENT_BIN=/usr/local/bin/hatchling-agent
# The app's host and its browser run as root here: the broker's owner is
# root, not the user who ran sudo.
export HATCHLING_OWNER_UID=0
export HATCHLING_CELL_ID=cell-01
export HATCHLING_SPEECH=$3
export HATCHLING_CELL_CGROUP=$4
export HATCHLING_VAULT_DIR=$home/vault
export HATCHLING_SCHEDULER_DIR=$home/schedules
export HATCHLING_CONVERSATION_DIR=$home/conversation
export HATCHLING_ARTIFACT_DIR=$home/artifacts
export HATCHLING_ARTIFACT_BUILDERS=page=page-builder@1.0.0
export HATCHLING_CHANNEL_INGRESS=$home/ingress.sock
export HATCHLING_API_SOCKET=$home/api.sock
export HATCHLING_UI_SOCKET=$home/ui.sock
export HATCHLING_SCHEDULER_MODEL_ENDPOINT=http://localhost:18093/v1
export HATCHLING_SCHEDULER_MODEL_NAME=calls
export HATCHLING_EGRESS_ALLOWLIST=local-keyless:localhost:18093
export HATCHLING_EGRESS_GRANTS=localhost:18093
export HATCHLING_API_GRANTS=egress:localhost:18093,channel-send:local

python3 scripts/call_model.py 18093 2> "$logs/model.log" &
model=$!
hatchling-broker migrate-vault > "$logs/migrate.log" 2>&1
hatchling-broker > "$logs/broker.log" 2>&1 &
broker=$!
for _ in $(seq 100); do [ -S "$HATCHLING_UI_SOCKET" ] && break; sleep 0.1; done
[ -S "$HATCHLING_UI_SOCKET" ] || { echo "the broker didn't start"; cat "$logs/broker.log"; exit 1; }
HATCHLING_HOST_UI=$PWD/frontend/dist hatchling-host > "$logs/host.log" 2>&1 &
host=$!
address=
for _ in $(seq 100); do
  address=$(grep -oE "http://127\.0\.0\.1:[0-9]+/#hatchling-ui=[0-9a-f]+" "$logs/host.log" | head -1 || true)
  [ -n "$address" ] && break
  sleep 0.1
done
[ -n "$address" ] || { echo "the host printed no address"; cat "$logs/host.log"; exit 1; }

touch "$page/before"
TMPDIR=$page HATCHLING_E2E_SCREENSHOTS=$logs HATCHLING_E2E_MODEL_LOG=$logs/model.log \
  "$app_python" scripts/call_end_to_end.py "$address" "$page/microphone.wav"
# A minute of a call's sound is 1.9 MB, or 5.8 MB as the browser had it.
held=$(find "$home" "$logs" /tmp /var/tmp /dev/shm /run -path "$page" -prune -o \
  -type f -newer "$page/before" -size +64k ! -name '*.png' -printf '%s %p\n' 2> /dev/null)
[ -z "$held" ] || { echo "something as large as sound was written during the call:"; echo "$held"; exit 1; }
echo "nothing as large as sound was written"
