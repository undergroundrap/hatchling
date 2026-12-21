#!/bin/sh
# Gets Hatchling and installs it as a service, in one command, with nothing
# but curl: no clone, no GitHub CLI. See docs/install.md#quick-install.
#
#   curl -fsSLO https://github.com/undergroundrap/hatchling/releases/latest/download/get-hatchling.sh
#   sh get-hatchling.sh
#
# Read it first: it's short, and it asks before anything big.
#
# Run it as yourself, not as root: it asks for sudo once, to install. It
#   1. checks this machine can run Hatchling (Linux with systemd, x86_64 or
#      aarch64);
#   2. downloads the release's programs, app and installer, and on x86_64
#      the agent's computer's image, into a directory of its own, and
#      checks every file against the release's SHA256SUMS:
#      one that differs, or isn't listed, stops it before anything is
#      installed;
#   3. makes sure a model is there to answer: Ollama, on this machine, with
#      the model (qwen3.5:9b unless --model names another), which it offers
#      to pull. Without Ollama it says how to install it, or to use a hosted
#      model, and stops: it doesn't install other people's software for you.
#      With --hosted there's no model on this machine at all: the
#      installer asks for the provider's key at its own prompt;
#   4. runs the release's scripts/install.sh with sudo, which checks the
#      files again, installs the service, and prints the app's address.
#
# Options:
#   --hosted <provider>     a hosted model, with no GPU or Ollama needed:
#                           openrouter, OpenRouter's free 1,000,000-token
#                           one; openai, OpenAI's gpt-6.2-astra; or
#                           anthropic, Anthropic's claude-opus-5-5, each
#                           unless --model names another of theirs. OpenAI's
#                           and Anthropic's are paid, and set a spend limit
#                           of $100 a month when none is set
#   --add <providers>       more set up beside it, to switch to in the app:
#                           openrouter, openai or anthropic, comma-separated
#                           (openai,anthropic), each asking for its key
#   --model <name>          the model, on Ollama (default qwen3.5:9b)
#   --model-endpoint <url>  a model server on this machine other than
#                           Ollama's: it must already have the model
#   --yes                   ask nothing: pull the model, and leave a WSL distro
#                           as it is, open to Windows or not
#   --version <tag>         another release than this script's
#   --from-url <url>        where the release's files are, for a mirror
#                           (https://, or file:// for a local copy)
#
# This file, as the release publishes it, names its own version below, so
# the files it downloads are the ones released with it. Any other model is
# one command after (use-hosted <provider> --add), then a switch in the
# app: docs/hosted-models.md.
set -eu

REPO=undergroundrap/hatchling
VERSION=latest
# Ollama's address: OLLAMA_HOST, as Ollama itself reads it, when it's one
# on this machine; else its default.
case "${OLLAMA_HOST:-}" in
  http://localhost:[0-9]*|http://127.0.0.1:[0-9]*) OLLAMA=${OLLAMA_HOST%/}/v1 ;;
  localhost:[0-9]*|127.0.0.1:[0-9]*) OLLAMA=http://${OLLAMA_HOST%/}/v1 ;;
  *) OLLAMA=http://localhost:11434/v1 ;;
esac
PORT=${OLLAMA#http://}
PORT=${PORT%/v1}
PORT=${PORT#*:}
case "$PORT" in
  ''|*[!0-9]*) OLLAMA=http://localhost:11434/v1 ;;
esac
DEFAULT_MODEL=qwen3.5:9b

say() { echo "== $*"; }
fail() { echo "get-hatchling: $*" >&2; exit 1; }
usage() {
  echo "usage: sh get-hatchling.sh [--hosted openrouter|openai|anthropic] [--add <providers>] [--model <name>] [--model-endpoint <url>] [--yes] [--version <tag>] [--from-url <url>]" >&2
  exit 64
}

MODEL= ENDPOINT= YES= FROM_URL= HOSTED= ADD=
while [ $# -gt 0 ]; do
  case "$1" in
    --hosted) HOSTED=${2:-}; shift 2 || usage ;;
    --add) ADD=${2:-}; shift 2 || usage ;;
    --model) MODEL=${2:-}; shift 2 || usage ;;
    --model-endpoint) ENDPOINT=${2:-}; shift 2 || usage ;;
    --yes) YES=1; shift ;;
    --version) VERSION=${2:-}; shift 2 || usage ;;
    --from-url) FROM_URL=${2:-}; shift 2 || usage ;;
    -h|--help) sed -n '2,/^set -eu$/{/^#/p}' "$0"; exit 0 ;;
    *) usage ;;
  esac
done
case "$HOSTED" in
  '') [ -n "$MODEL" ] || MODEL=$DEFAULT_MODEL ;;
  openrouter|openai|anthropic) [ -z "$ENDPOINT" ] || fail "--hosted and --model-endpoint are two models to use: use one, and --add the others beside it" ;;
  *) fail "--hosted names a provider Hatchling knows: openrouter, openai or anthropic" ;;
esac
# Each provider --add names, as the installer checks it, before anything
# is downloaded: one Hatchling knows, once, and not the one used.
case "$ADD" in
  *[!a-z,]*) fail "--add names providers Hatchling knows, comma-separated: openrouter, openai or anthropic" ;;
esac
named=
for provider in $(printf '%s' "$ADD" | tr ',' ' '); do
  case "$provider" in
    openrouter|openai|anthropic) ;;
    *) fail "--add names providers Hatchling knows, comma-separated: openrouter, openai or anthropic" ;;
  esac
  case " $named $HOSTED " in
    *" $provider "*) fail "--add names $provider, which is set up already" ;;
  esac
  named="$named $provider"
done
case ",$ADD," in
  *,,*) [ -z "$ADD" ] || fail "--add names providers Hatchling knows, comma-separated: openrouter, openai or anthropic" ;;
esac
case "$MODEL" in
  *[!A-Za-z0-9._:/-]*) fail "--model has a character a model's name doesn't: $MODEL" ;;
esac
case "$VERSION" in
  latest|v[0-9]*) ;;
  *) fail "--version is a release's tag, such as v0.8.0" ;;
esac
case "$VERSION" in
  *[!A-Za-z0-9._-]*) fail "--version is a release's tag, such as v0.8.0" ;;
esac

# 1. This machine.
[ "$(id -u)" != 0 ] || fail "run it as yourself, not as root: it asks for sudo when it installs, and you are the owner the app answers"
[ "$(uname -s)" = Linux ] || fail "Hatchling runs on Linux (on Windows, in WSL2): docs/install.md#what-you-need"
case "$(uname -m)" in
  x86_64) TARGET=x86_64-unknown-linux-gnu ;;
  aarch64|arm64) TARGET=aarch64-unknown-linux-gnu ;;
  *) fail "no release for $(uname -m): Hatchling is built for x86_64 and aarch64" ;;
esac
if [ ! -d /run/systemd/system ]; then
  if grep -qi microsoft /proc/sys/kernel/osrelease 2> /dev/null; then
    fail "systemd isn't running, and Hatchling runs as its service. In WSL, add [boot] systemd=true to /etc/wsl.conf, run \`wsl --shutdown\` in Windows, open this distro again, and run this again."
  fi
  fail "systemd isn't running, and Hatchling runs as its service: docs/install.md#what-you-need"
fi
for tool in curl sha256sum tar sudo; do
  command -v "$tool" > /dev/null || fail "it needs $tool, which isn't installed"
done

# Asks `question`; yes with --yes, or when the answer is empty or y.
ask() {
  [ -z "$YES" ] || return 0
  [ -r /dev/tty ] || fail "$1 Nobody is here to answer: run it again with --yes, or do it first."
  printf '%s [Y/n] ' "$1" > /dev/tty
  read -r answer < /dev/tty || answer=n
  case "$answer" in ''|y|Y|yes|Yes) return 0 ;; *) return 1 ;; esac
}

# 2. The release's files, checked.
if [ -z "$FROM_URL" ]; then
  if [ "$VERSION" = latest ]; then
    FROM_URL=https://github.com/$REPO/releases/latest/download
  else
    FROM_URL=https://github.com/$REPO/releases/download/$VERSION
  fi
fi
case "$FROM_URL" in
  https://*) PROTO='=https' ;;
  file:///*) PROTO='=file' ;;
  *) fail "--from-url is https://, or file:// for a copy on this machine" ;;
esac
DIR=$(mktemp -d "${TMPDIR:-/tmp}/hatchling-get.XXXXXXXX")
trap 'rm -rf "$DIR"' EXIT
trap 'exit 130' INT TERM
chmod 755 "$DIR"
FILES="SHA256SUMS hatchling-broker-$TARGET hatchling-agent-$TARGET hatchling-host-$TARGET hatchling-browser-$TARGET hatchling-ui.tar.gz hatchling-installer.tar.gz"
say "downloading Hatchling ($VERSION, $TARGET) from $FROM_URL"
for file in $FILES; do
  curl --proto "$PROTO" --tlsv1.2 -fsSL --retry 3 -o "$DIR/$file" "$FROM_URL/$file" \
    || fail "couldn't download $file: is $VERSION a release with get-hatchling.sh (0.8.0 or later)?"
done
# The agent's computer's image, on x86_64, when the release has one (0.9.0
# and later): checked as the rest are, and again by the installer, which
# admits it only when its hash tree verifies.
ROOM="room-system-x86_64.squashfs room-system-x86_64.verity room-system-x86_64.root-hash"
if [ "$TARGET" = x86_64-unknown-linux-gnu ] && grep -q "  room-system-x86_64.squashfs\$" "$DIR/SHA256SUMS"; then
  say "downloading the agent's computer's image"
  for file in $ROOM; do
    curl --proto "$PROTO" --tlsv1.2 -fsSL --retry 3 -o "$DIR/$file" "$FROM_URL/$file" \
      || fail "couldn't download $file, the agent's computer's image: nothing was installed"
  done
  FILES="$FILES $ROOM"
fi
# What hears and speaks in a call, when the release has it (0.14.0 and later).
# Its models aren't in it: `voice on` gets them, if the owner wants calls.
if grep -q "  hatchling-speech-$TARGET\$" "$DIR/SHA256SUMS"; then
  curl --proto "$PROTO" --tlsv1.2 -fsSL --retry 3 -o "$DIR/hatchling-speech-$TARGET" "$FROM_URL/hatchling-speech-$TARGET" \
    || fail "couldn't download hatchling-speech-$TARGET: nothing was installed"
  FILES="$FILES hatchling-speech-$TARGET"
fi
say "checking every file against the release's SHA256SUMS"
for file in $FILES; do
  [ "$file" = SHA256SUMS ] && continue
  grep -q "  $file\$" "$DIR/SHA256SUMS" || fail "$file isn't in SHA256SUMS: nothing was installed"
done
(cd "$DIR" && sha256sum --check --ignore-missing --quiet SHA256SUMS) \
  || fail "a file differs from SHA256SUMS: nothing was installed"
if command -v gh > /dev/null; then
  echo "   To check who built them too: gh attestation verify $DIR/<file> --repo $REPO"
fi

# The installer: scripts/install.sh and packaging/, plain files and
# directories only (a link could point outside), and nothing outside them.
tar -tzf "$DIR/hatchling-installer.tar.gz" > "$DIR/installer.list" || fail "the installer doesn't read as a tar file"
tar -tvzf "$DIR/hatchling-installer.tar.gz" | cut -c1 | grep -qv '^[-d]$'   && fail "the installer holds something other than files and directories: nothing was installed"
while IFS= read -r entry; do
  case "$entry" in
    /*|*..*) fail "the installer holds $entry, outside its own directory: nothing was installed" ;;
    scripts/install.sh|packaging/*|scripts/|packaging) ;;
    *) fail "the installer holds $entry, which an installer doesn't: nothing was installed" ;;
  esac
done < "$DIR/installer.list"
mkdir "$DIR/installer"
tar -xzf "$DIR/hatchling-installer.tar.gz" -C "$DIR/installer" --no-same-owner --no-same-permissions
[ -f "$DIR/installer/scripts/install.sh" ] && [ -d "$DIR/installer/packaging" ] \
  || fail "the installer has no scripts/install.sh and packaging/"

# 3. A model to answer.
if [ -n "$HOSTED" ]; then
  say "using a hosted model, from $HOSTED: the installer asks for its key"
elif [ -n "$ENDPOINT" ]; then
  say "using the model server at $ENDPOINT: the installer checks it has $MODEL"
else
  ENDPOINT=$OLLAMA
  if command -v nvidia-smi > /dev/null; then
    MIB=$(nvidia-smi --query-gpu=memory.total --format=csv,noheader,nounits 2> /dev/null | head -1 | tr -dc 0-9)
    if [ -n "$MIB" ] && [ "$MIB" -lt 7500 ]; then
      echo "   This GPU has $MIB MiB: $MODEL runs partly on the CPU, more slowly. A hosted model is one command after: docs/hosted-models.md"
    fi
  else
    echo "   No NVIDIA GPU found: a local model may run on the CPU, slowly. A hosted model is one command after: docs/hosted-models.md"
  fi
  if ! command -v ollama > /dev/null; then
    fail "Hatchling needs a model to answer, and Ollama isn't installed. Install it from https://ollama.com/download (on Linux, its own script: curl -fsSL https://ollama.com/install.sh | sh), then run this again. Or use a hosted model, with no GPU needed: sh get-hatchling.sh --hosted openrouter (an OpenRouter key; a free one works), or --hosted openai or --hosted anthropic (a paid key from them)."
  fi
  TAGS=$(curl -fsS --max-time 5 "${ENDPOINT%/v1}/api/tags" 2> /dev/null) \
    || fail "Ollama is installed but doesn't answer at ${ENDPOINT%/v1}: start it (sudo systemctl start ollama), then run this again."
  case "$TAGS" in
    *"\"name\":\"$MODEL\""*|*"\"name\":\"$MODEL:latest\""*) say "Ollama has $MODEL" ;;
    *)
      if [ "$MODEL" = "$DEFAULT_MODEL" ]; then size=" (about 6.6 GB)"; else size=; fi
      ask "Ollama doesn't have $MODEL yet. Download it now$size?" \
        || fail "Hatchling needs a model: \`ollama pull $MODEL\`, then run this again."
      say "ollama pull $MODEL"
      ollama pull "$MODEL" || fail "ollama pull $MODEL failed"
      ;;
  esac
fi

# 4. Install, with the release's own installer. It checks who built the
# files with gh when gh is here and signed in, and refuses them if they
# aren't this project's. Without gh it can't check, and this script asks it
# to go on (--unverified), saying so: whoever could replace the release's
# files could replace this script too, so only checking this script first
# protects a first install (docs/install.md, "Quick install") (#627).
# Enabled once the rest is set up: an install that stopped for want of a key
# isn't here yet.
UPDATED=
! systemctl is-enabled --quiet hatchling.service 2> /dev/null || UPDATED=1
say "installing: sudo asks for your password"
set -- --from "$DIR" --unverified
if [ -n "$HOSTED" ]; then
  set -- "$@" --hosted "$HOSTED"
  [ -z "$MODEL" ] || set -- "$@" --model "$MODEL"
else
  set -- "$@" --model-endpoint "$ENDPOINT" --model "$MODEL"
fi
[ -z "$ADD" ] || set -- "$@" --add "$ADD"
sudo sh "$DIR/installer/scripts/install.sh" "$@"
# Any of the four can be switched to later: each other one is a command.
others=
for provider in openrouter openai anthropic; do
  case ",$HOSTED,$ADD," in
    *",$provider,"*) ;;
    *) others="$others $provider" ;;
  esac
done
if [ -n "$others" ] || [ -n "$HOSTED" ]; then
  echo
  echo "Another model too? Set one of these up beside it in your own terminal, where a hosted one asks for its key:"
  [ -z "$HOSTED" ] || echo "  sudo hatchling-broker use-local --model qwen3.5:9b --add   (on this machine, with Ollama)"
  for provider in $others; do
    echo "  sudo hatchling-broker use-hosted $provider --add"
  done
fi
echo "Switch between them in the app, under Settings, General, Model, or with: hatchling-broker models"

# WSL stops a distro soon after its last terminal closes, and Hatchling with
# it. The fix is the owner's to make, on Windows, in their own PowerShell.
case "${WSL_DISTRO_NAME:-}" in
  ''|*[!A-Za-z0-9._-]*) ;;
  *)
    echo
    echo "On Windows, WSL stops Hatchling about 30 seconds after your last terminal closes."
    echo "To keep it running while you're logged in, run this once in PowerShell, not as administrator"
    echo "(docs/install.md, \"Keep it running on Windows\"):"
    echo
    printf '%s\n' '  $p="$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Startup\Hatchling.lnk"; $s=(New-Object -ComObject WScript.Shell).CreateShortcut($p); $s.TargetPath="$env:WINDIR\System32\conhost.exe"; $s.Arguments="--headless wsl.exe -d '"$WSL_DISTRO_NAME"' --exec sleep infinity"; $s.Save(); Start-Process $p'

    # Windows Setup cuts its own distro off from Windows. This one is the
    # owner's, with other things in it, so it's asked, and never taken as yes.
    # Not again at each update: doctor goes on saying it. Last, so stopping
    # here leaves nothing unsaid.
    seal=0
    [ -n "$UPDATED" ] || ! command -v hatchling-broker > /dev/null \
      || hatchling-broker windows-seal status > /dev/null 2>&1 || seal=$?
    # 1 is open, by its settings. Anything else has nothing to change here.
    [ "$seal" = 1 ] || exit 0
    later() { echo "$1 To cut it off later: sudo hatchling-broker windows-seal on"; }
    echo
    echo "This distro isn't cut off from Windows: programs in it may read your Windows drives, or start Windows programs."
    echo "Hatchling's agent can't, from inside its sandbox. Cutting the distro off is a second wall behind that one."
    echo "It's for everything in this distro: you'd no longer see C: in it, or start Windows programs from it."
    answer=
    if [ -z "$YES" ] && (: < /dev/tty) 2> /dev/null; then
      trap 'echo; later "Stopped."; exit 0' INT
      printf 'Cut this distro off from Windows? [y/N] ' > /dev/tty
      read -r answer < /dev/tty || answer=
    fi
    case "$answer" in
      y|Y|yes|Yes)
        sudo env WSL_DISTRO_NAME="$WSL_DISTRO_NAME" hatchling-broker windows-seal on \
          || later "That didn't work, and Hatchling is installed all the same." ;;
      *) later "It's left as it was." ;;
    esac
    ;;
esac
