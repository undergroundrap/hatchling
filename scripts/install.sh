#!/bin/sh
# Installs Hatchling as a service that starts at boot. See docs/install.md.
#
#   sudo scripts/install.sh --from <dir> --model-endpoint <url> --model <name>
#                           [--ollama-context <tokens>] [--add <providers>] [--force]
#   sudo scripts/install.sh --from <dir> --hosted openrouter|openai|anthropic
#                           [--model <id>] [--add <providers>] [--force]
#   sudo scripts/install.sh --from <dir> --keep-model
#
# Each takes [--unverified] and [--allow-older]: see below.
#
# Run it as root, with sudo, from a clone of the version you install: the
# user who ran sudo is the owner, the one the app answers.
#
# <dir> holds the programs, as a release has them (hatchling-broker-<target>
# and so on) or as a build leaves them (target/release), and the app, as
# hatchling-ui.tar.gz or a built directory named ui. When it holds the
# release's SHA256SUMS, every file is checked against it before anything is
# installed, and one that differs stops the install. Then who built them is
# checked with gh, as the owner (packaging/release-provenance.sh): a release
# its project's workflow didn't build stops the install, and so does one
# that can't be checked (no gh, signed out, offline), unless --unverified
# asks to install it unchecked (#627). A release older than the one
# installed stops it too, unless --allow-older asks for it. Windows Setup
# verifies its own files, so it skips the gh check.
#
# The model is an OpenAI-compatible endpoint on this machine, such as
# Ollama's (http://localhost:11434/v1), or, with --hosted, a hosted one with
# no model on this machine at all: `hatchling-broker use-hosted` sets it up
# once the vault is sealed, and asks for its key at its own prompt, here (a
# key typed or piped, never an argument). A key not given stops the
# install before anything starts. OpenAI's and Anthropic's are paid: with no
# spend limit set, use-hosted sets one of $100 a month. docs/hosted-models.md
# has the rest.
#
# --add sets up more providers beside the model used, for the owner to
# switch to in the app: <providers> is openrouter, openai or anthropic, or
# more than one, comma-separated (openai,anthropic). Each is set up by
# `use-hosted <provider> --add`, asking for its key at its own prompt, in a
# terminal. Piped, the input is the model used's key alone: a provider
# added must have its key in the vault already, or is set up after, its key
# piped to `sudo hatchling-broker use-hosted <provider> --add`.
#
# --keep-model updates an install, leaving its model and its server as they
# are: it needs the configuration of the install it updates.
#
# --windows-setup is Windows Setup's: the Start menu opens the app, fetching
# its address each time, so the address, a key to the agent, isn't printed
# (#583). Setup shows what it prints as it comes, so the hosted model's
# prompt for its key works.
#
# When that's Ollama, running as its systemd service, it sizes the model's
# window to this machine: 65,536 tokens when the model fits on the GPU with
# it, else 32,768 (Ollama's default can be 4,096, too small for an agent).
# It loads the model at each size and asks how it fits. A window of 65,536
# or more is kept, and so is one of 32,768 or more set by anyone but this
# installer. It writes a drop-in of its own,
# /etc/systemd/system/ollama.service.d/zz-hatchling-context.conf, which it
# names, and which removing undoes. --ollama-context sets a size instead; 0
# leaves Ollama as it is.
#
# It installs:
#   /usr/local/bin/hatchling-{broker,agent,host,browser}
#   /usr/local/bin/hatchling-speech                    what hears and speaks in a
#                                                      call, when <dir> has it. Its
#                                                      models come with
#                                                      `hatchling-broker voice on`
#   /usr/local/share/hatchling/ui                      the app
#   /usr/local/share/hatchling/skills/<name>           the skills Hatchling ships,
#                                                      each off until the owner
#                                                      enables it (a skill of
#                                                      the owner's own is left)
#   /etc/hatchling/skill-trust-roots                   who signs them (kept if
#                                                      it's there)
#   /etc/hatchling/hatchling.env                       the configuration (kept
#                                                      if it's there; --force
#                                                      writes it again)
#   /etc/systemd/system/hatchling.service              the broker, as root
#   /etc/systemd/system/hatchling-host@.service        the app's host, run as the
#                                                      owner (hatchling-host@<owner>)
#   /etc/sysusers.d/hatchling.conf, /etc/tmpfiles.d/hatchling.conf
#   /usr/local/share/hatchling/room                    the agent's computer's image,
#   /etc/hatchling/room-image.admission                and the record that admits it,
#                                                      from a release on x86_64 (or
#                                                      Windows Setup), once its
#                                                      checksums and hash tree verify
# then makes the users and directories, seals the vault, starts both
# services, and prints the app's address, on a terminal.
set -eu

usage() {
  echo "usage: sudo scripts/install.sh --from <dir> --model-endpoint <url> --model <name> [--ollama-context <tokens>] [--add <providers>] [--force]" >&2
  echo "       sudo scripts/install.sh --from <dir> --hosted openrouter|openai|anthropic [--model <id>] [--add <providers>] [--force]" >&2
  echo "       --add sets up more beside it, to switch to: openrouter, openai or anthropic, comma-separated (openai,anthropic)" >&2
  echo "       sudo scripts/install.sh --from <dir> --keep-model" >&2
  echo "       each also takes --unverified (install a release whose builder can't be checked)" >&2
  echo "       and --allow-older (install a release older than the one installed)" >&2
  exit 64
}
# Set while a protected install's service is stopped for an upgrade: a
# failure then starts it again, so a failed upgrade doesn't leave Hatchling
# down. It comes back locked, as after any restart.
STOPPED_LOCKED=
fail() {
  echo "install.sh: $*" >&2
  if [ -n "$STOPPED_LOCKED" ] && systemctl start hatchling.service > /dev/null 2>&1; then
    echo "install.sh: Hatchling is started again, and locked, as after any restart: sudo hatchling-broker unlock" >&2
  fi
  exit 1
}
say() { echo "== $*"; }

FROM= ENDPOINT= MODEL= FORCE= OLLAMA_CONTEXT= HOSTED= ADD= ALSO= KEEP_MODEL= WINDOWS_ROOM_BUNDLE= WINDOWS_SETUP=
PROVENANCE_UNVERIFIED= PROVENANCE_ALLOW_OLDER=
while [ $# -gt 0 ]; do
  case "$1" in
    --from) FROM=${2:-}; shift 2 || usage ;;
    --hosted) HOSTED=${2:-}; shift 2 || usage ;;
    --add) ADD=${2:-}; shift 2 || usage ;;
    --model-endpoint) ENDPOINT=${2:-}; shift 2 || usage ;;
    --model) MODEL=${2:-}; shift 2 || usage ;;
    --ollama-context) OLLAMA_CONTEXT=${2:-}; shift 2 || usage ;;
    --force) FORCE=1; shift ;;
    --keep-model) KEEP_MODEL=1; shift ;;
    --windows-room-bundle) WINDOWS_ROOM_BUNDLE=1; shift ;;
    --windows-setup) WINDOWS_SETUP=1; shift ;;
    --unverified) PROVENANCE_UNVERIFIED=1; shift ;;
    --allow-older) PROVENANCE_ALLOW_OLDER=1; shift ;;
    *) usage ;;
  esac
done
[ -n "$FROM" ] || usage
if [ -n "$KEEP_MODEL" ]; then
  [ -z "$HOSTED$ADD$ENDPOINT$MODEL$OLLAMA_CONTEXT$FORCE" ] \
    || fail "--keep-model updates an install as it is: it takes no model, and no --force"
  [ -f /etc/hatchling/hatchling.env ] || fail "--keep-model updates an install, and there's none here"
elif [ -n "$HOSTED" ]; then
  # A provider use-hosted knows by name: it has the endpoint, model and
  # window.
  case "$HOSTED" in
    openrouter|openai|anthropic) ;;
    *) fail "--hosted names a provider Hatchling knows: openrouter, openai or anthropic (for another, install with a local model, then docs/hosted-models.md)" ;;
  esac
  [ -z "$ENDPOINT" ] || fail "--hosted and --model-endpoint are two models to use: use one, and --add the others beside it (docs/hosted-models.md)"
  [ -z "$OLLAMA_CONTEXT" ] || fail "--ollama-context is for a local model, not --hosted"
else
  [ -n "$ENDPOINT" ] && [ -n "$MODEL" ] || usage
fi
# The providers set up beside it: each one use-hosted knows, once, and not
# the one used.
if [ -n "$ADD" ]; then
  # Split at the commas alone, with nothing expanded.
  set -f
  SPLIT=$IFS
  IFS=,
  for provider in $ADD; do
    case "$provider" in
      openrouter|openai|anthropic) ;;
      *) fail "--add names providers Hatchling knows: openrouter, openai or anthropic, comma-separated (for another, install, then docs/hosted-models.md)" ;;
    esac
    case " $ALSO $HOSTED " in
      *" $provider "*) fail "--add names $provider, which is set up already" ;;
    esac
    ALSO="${ALSO:+$ALSO }$provider"
  done
  IFS=$SPLIT
  set +f
  [ -n "$ALSO" ] || fail "--add names no provider"
fi

[ "$(id -u)" = 0 ] || fail "run it as root, with sudo"
OWNER=${SUDO_UID:-}
case "$OWNER" in
  ''|0) fail "run it with sudo as the user who owns Hatchling, not as root itself" ;;
esac
OWNER_NAME=$(id -nu "$OWNER") || fail "no user with uid $OWNER"
command -v systemctl > /dev/null || fail "Hatchling's service needs systemd"
HERE=$(cd "$(dirname "$0")/.." && pwd -P)
PACKAGING=$HERE/packaging
[ -d "$PACKAGING" ] || fail "no packaging/ beside this script: run it from a clone"
. "$PACKAGING/another-hatchling.sh"
refuse_another_hatchling

# The model: an http endpoint on this machine, as host:port, unless it's
# hosted.
HOSTPORT= RENAMED=
if [ -z "$HOSTED$KEEP_MODEL" ]; then
  . "$PACKAGING/local-model-address.sh"
  local_model_address
fi
case "$MODEL" in
  *[!A-Za-z0-9._:/-]*) fail "--model has a character a model's name doesn't: $MODEL" ;;
esac
case "$OLLAMA_CONTEXT" in
  ''|0) ;;
  *[!0-9]*) fail "--ollama-context is a number of tokens, or 0: $OLLAMA_CONTEXT" ;;
  *) [ "$OLLAMA_CONTEXT" -ge 8192 ] || fail "--ollama-context is at least 8192, what the agent needs, or 0" ;;
esac

# The files: each program, plain or as a release names it, and the app.
case "$(uname -m)" in
  x86_64) TARGET=x86_64-unknown-linux-gnu ;;
  aarch64|arm64) TARGET=aarch64-unknown-linux-gnu ;;
  *) fail "no release for $(uname -m)" ;;
esac
FROM=$(cd "$FROM" && pwd -P) || fail "no directory $FROM"
if [ -n "$WINDOWS_ROOM_BUNDLE" ]; then
  . "$PACKAGING/install-room-image.sh"
  say "checking the bundled Room image offline"
  room_prepare windows
fi
found() { # program
  for name in "$1-$TARGET" "$1"; do
    if [ -f "$FROM/$name" ]; then echo "$FROM/$name"; return; fi
  done
  [ "$1" = hatchling-speech ] || fail "$FROM holds no $1 (or $1-$TARGET)"
}
BROKER=$(found hatchling-broker); AGENT=$(found hatchling-agent)
HOST=$(found hatchling-host); BROWSER=$(found hatchling-browser)
# A release from before calls has none, and a build of your own needn't.
SPEECH=$(found hatchling-speech)
if [ -f "$FROM/hatchling-ui.tar.gz" ]; then UI=$FROM/hatchling-ui.tar.gz
elif [ -d "$FROM/ui" ]; then UI=$FROM/ui
else fail "$FROM holds no app: hatchling-ui.tar.gz, or a built ui directory"
fi
. "$PACKAGING/release-provenance.sh"
if [ -f "$FROM/SHA256SUMS" ]; then
  say "checking every file against SHA256SUMS"
  (cd "$FROM" && sha256sum --check --ignore-missing --quiet SHA256SUMS) \
    || fail "a file differs from SHA256SUMS: nothing was installed"
  for file in "$BROKER" "$AGENT" "$HOST" "$BROWSER" ${SPEECH:+"$SPEECH"} "$UI"; do
    [ -d "$file" ] && continue
    grep -q "  $(basename "$file")\$" "$FROM/SHA256SUMS" \
      || fail "$(basename "$file") isn't in SHA256SUMS: nothing was installed"
  done
  # Who built them (#556): SHA256SUMS attested by the release workflow,
  # checked with gh; one that can't be checked stops here unless
  # --unverified (#627). Windows Setup's payload is verified with Setup.
  if [ -z "$WINDOWS_ROOM_BUNDLE$WINDOWS_SETUP" ]; then
    OWNER_HOME=$(getent passwd "$OWNER_NAME" | cut -d: -f6)
    release_provenance
  fi
else
  say "no SHA256SUMS in $FROM: the files aren't checked (a build of your own)"
fi
# Never older than what's installed, unless asked (#627).
refuse_older "$(broker_version /usr/local/bin/hatchling-broker /usr/local/bin)" \
  "$(broker_version "$BROKER" /usr/local/bin)"
# The agent's computer's image, from a release that has one (WO-038): its
# SHA256SUMS lists it, and this is x86_64. Admitted below, once
# cryptsetup-bin is here to check it.
ROOM_FILES="room-system-x86_64.squashfs room-system-x86_64.verity room-system-x86_64.root-hash"
ROOM_RELEASE= ROOM_READY=
if [ -z "$WINDOWS_ROOM_BUNDLE" ] && [ "$TARGET" = x86_64-unknown-linux-gnu ] && [ -f "$FROM/SHA256SUMS" ] \
  && grep -q "  room-system-x86_64.squashfs\$" "$FROM/SHA256SUMS"; then
  ROOM_RELEASE=1
  . "$PACKAGING/install-room-image.sh"
  # Checked again as they're copied; here, so a refusal installs nothing.
  room_owned "$FROM" && room_owned "$FROM/SHA256SUMS" \
    || fail "$FROM holds the agent's computer's image, so it and its SHA256SUMS must be root's or $OWNER_NAME's, and nobody else's to write: nothing was installed"
  for file in $ROOM_FILES; do
    grep -q "  $file\$" "$FROM/SHA256SUMS" \
      || fail "$file, part of the agent's computer's image, isn't in SHA256SUMS: nothing was installed"
    if [ -e "$FROM/$file" ] || [ -L "$FROM/$file" ]; then
      room_owned "$FROM/$file" \
        || fail "$FROM/$file must be root's or $OWNER_NAME's, and nobody else's to write: nothing was installed"
    fi
  done
fi

say "installing the programs and the app"
for pair in "$BROKER:hatchling-broker" "$AGENT:hatchling-agent" "$HOST:hatchling-host" "$BROWSER:hatchling-browser" ${SPEECH:+"$SPEECH:hatchling-speech"}; do
  install -m 755 "${pair%%:*}" "/usr/local/bin/${pair##*:}"
done
mkdir -p /usr/local/share/hatchling
rm -rf /usr/local/share/hatchling/ui
if [ -d "$UI" ]; then cp -R "$UI" /usr/local/share/hatchling/ui
else tar -xzf "$UI" -C /usr/local/share/hatchling
fi
# The app's alone: a `voice on` running now takes files out of `speech`
# meanwhile, and a file gone in between would end this script.
chmod a+rX /usr/local/share/hatchling
chmod -R a+rX /usr/local/share/hatchling/ui

# The skills Hatchling ships (WO-046), signed by its maintainer: each
# replaced whole, by name, root's and nobody else's to write, as the broker
# requires. A skill of the owner's own, in the same directory, is left.
# None is used until the owner enables it in the app.
say "installing Hatchling's skills: each is off until you enable it (Settings, Skills)"
SKILLS=/usr/local/share/hatchling/skills
mkdir -p "$SKILLS"
chown root:root "$SKILLS"
chmod 755 "$SKILLS"
for skill in "$PACKAGING"/skills/*/; do
  name=$(basename "$skill")
  stage=/usr/local/share/hatchling/.skill-$name.new
  rm -rf "$stage"
  cp -R "$skill" "$stage"
  chown -R root:root "$stage"
  chmod -R u=rwX,go=rX "$stage"
  rm -rf "${SKILLS:?}/$name"
  mv "$stage" "$SKILLS/$name"
done
# Who signs them: the maintainer's public key. One that's there is the
# owner's to keep, as it is: taking the key out turns Hatchling's skills off.
ROOTS=/etc/hatchling/skill-trust-roots
mkdir -p -m 755 /etc/hatchling
if [ -e "$ROOTS" ] || [ -L "$ROOTS" ]; then
  say "keeping the skill signers you trust: $ROOTS"
else
  install -m 644 -o root -g root "$PACKAGING/skill-trust-roots" "$ROOTS"
fi

say "making Hatchling's users and its state directory"
install -D -m 644 "$PACKAGING/sysusers.d/hatchling.conf" /etc/sysusers.d/hatchling.conf
systemd-sysusers /etc/sysusers.d/hatchling.conf
install -D -m 644 "$PACKAGING/tmpfiles.d/hatchling.conf" /etc/tmpfiles.d/hatchling.conf
systemd-tmpfiles --create /etc/tmpfiles.d/hatchling.conf
for dir in sock vault schedules conversation library goals memory skills-enabled; do
  [ -d "/var/lib/hatchling/$dir" ] || mkdir -m 700 "/var/lib/hatchling/$dir"
done

ENV=/etc/hatchling/hatchling.env
# What a newer Hatchling keeps by default, added to a configuration kept
# from an older one: each setting only when it isn't there at all (one set
# empty was turned off, and stays off). A store added this way comes with
# the grants its packaged configuration gives it, the chat's among them;
# one already configured is left as it is. The file is backed up first.
KEPT_BY_DEFAULT="HATCHLING_CONVERSATION_DIR HATCHLING_LIBRARY_DIR HATCHLING_GOALS_DIR HATCHLING_MEMORY_DIR HATCHLING_SKILLS_DIR HATCHLING_SKILL_TRUST_ROOTS HATCHLING_SKILL_ENABLEMENTS_DIR"
# The settings are written whole or not at all: a disk that fills on the way
# leaves them as they were. What's added goes in a copy beside them, which
# has their owner and mode, and takes their place once every step has worked.
settings_unwritten() {
  rm -f "$ENV.new"
  fail "$ENV couldn't be written, so it's left as it was. See that its disk has room, then run this again"
}
settings_backup() {
  backup="$ENV.before-$(date +%Y%m%d-%H%M%S)"
  cp -p "$ENV" "$backup" || { rm -f "$backup"; settings_unwritten; }
}
settings_copy() {
  cp -p "$ENV" "$ENV.new" || settings_unwritten
  [ -z "$(tail -c 1 "$ENV.new")" ] || echo >> "$ENV.new" || settings_unwritten
}
settings_replace() { mv -f "$ENV.new" "$ENV" || settings_unwritten; }
keep_up() {
  added= grants=
  for key in $KEPT_BY_DEFAULT; do
    grep -q "^$key=" "$ENV" && continue
    added="$added $key"
    case $key in
      HATCHLING_GOALS_DIR)
        grep -q '^HATCHLING_GOALS_GRANTS=' "$ENV" || added="$added HATCHLING_GOALS_GRANTS"
        grants="$grants goals:" ;;
      HATCHLING_MEMORY_DIR)
        grep -q '^HATCHLING_MEMORY_GRANTS=' "$ENV" || added="$added HATCHLING_MEMORY_GRANTS"
        grants="$grants memory:" ;;
    esac
  done
  [ -n "$added" ] || return 0
  settings_backup
  settings_copy
  for key in $added; do
    grep "^$key=" "$PACKAGING/hatchling.env" >> "$ENV.new" || settings_unwritten
  done
  for kind in $grants; do
    extra=$(sed -n 's/^HATCHLING_API_GRANTS=//p' "$PACKAGING/hatchling.env" | tr ',' '\n' | grep "^$kind" | paste -sd, -)
    if [ -n "$extra" ] && grep -q '^HATCHLING_API_GRANTS=.' "$ENV.new"; then
      sed -i "s/^HATCHLING_API_GRANTS=.*/&,$extra/" "$ENV.new" || settings_unwritten
      added="$added ($extra for the app and its chat)"
    fi
  done
  settings_replace
  say "added what this version keeps for you:$added (the old configuration is $backup)"
}
# As keep_up does for the rest, and with no backup beside one it just made, or
# of settings this install wrote.
add_speech() {
  saved=
  if [ -n "$KEPT_CONFIG" ] && [ -z "$backup" ]; then
    settings_backup
    saved=1
  fi
  settings_copy
  echo HATCHLING_SPEECH=/usr/local/bin/hatchling-speech >> "$ENV.new" || settings_unwritten
  settings_replace
  [ -z "$saved" ] || say "added HATCHLING_SPEECH (the old configuration is $backup)"
}
# A fresh hosted install writes empty model fields before prompting for a key.
# If the user comes back to Windows Setup and chooses a local model instead,
# complete the model configuration without replacing their settings or vault.
RESUME_LOCAL=
if [ -n "$WINDOWS_ROOM_BUNDLE" ] && [ -z "$HOSTED$KEEP_MODEL" ] && [ -f "$ENV" ] \
  && grep -qx 'HATCHLING_SCHEDULER_MODEL_ENDPOINT=' "$ENV" \
  && grep -qx 'HATCHLING_SCHEDULER_MODEL_NAME=' "$ENV" \
  && [ "$(grep -cE '^[[:space:]]*HATCHLING_SCHEDULER_MODEL_(ENDPOINT|NAME)[[:space:]]*=' "$ENV")" = 2 ]; then
  RESUME_LOCAL=1
fi
KEPT_CONFIG= backup=
if [ -f "$ENV" ] && [ -z "$FORCE" ]; then
  KEPT_CONFIG=1
  say "keeping the configuration in $ENV (--force writes it again)"
  keep_up
else
  say "writing the configuration: $ENV"
  [ -z "$RENAMED" ] || say "$RENAMED"
  mkdir -p -m 755 /etc/hatchling
  # Hosted, the model's lines are left empty, and egress reaches no model
  # server yet: use-hosted sets them, after the vault is sealed.
  if [ -n "$HOSTED" ]; then
    sed -e "s|@OWNER_UID@|$OWNER|" -e "s|@MODEL_ENDPOINT@||" -e "s|@MODEL_NAME@||" \
        -e "s|local-keyless:@MODEL_HOSTPORT@||" -e "s|egress:@MODEL_HOSTPORT@,||" \
        -e "s|@MODEL_HOSTPORT@||g" "$PACKAGING/hatchling.env" > "$ENV.new"
  else
    sed -e "s|@OWNER_UID@|$OWNER|" -e "s|@MODEL_ENDPOINT@|$ENDPOINT|" \
        -e "s|@MODEL_NAME@|$MODEL|" -e "s|@MODEL_HOSTPORT@|$HOSTPORT|g" \
        "$PACKAGING/hatchling.env" > "$ENV.new"
  fi
  grep -q '^[^#]*@[A-Z_][A-Z_]*@' "$ENV.new" && fail "the packaged configuration has a placeholder this installer doesn't fill"
  chmod 600 "$ENV.new"
  mv "$ENV.new" "$ENV"
fi
# An older install may name its model's server on this machine as 127.0.0.1,
# which no chat can use (#1422). It's written as localhost before doctor looks,
# and each change is said. A configuration it can't mend is doctor's to name.
if [ -n "$KEPT_CONFIG" ]; then
  /usr/local/bin/hatchling-broker mend-address \
    || say "not everything could be put right: if doctor, below, finds something wrong, it says what to do"
fi

say "installing the services"
install -D -m 644 "$PACKAGING/systemd/hatchling.service" /etc/systemd/system/hatchling.service
SYSTEMD=$(systemctl --version | sed -n '1s/^systemd \([0-9]*\).*/\1/p')
# The controllers a cell's cgroup needs that this machine's cgroups don't
# offer: none, on most. A container or a restricted VM may offer none of
# them, and a broker given a cgroup there stops at every start.
no_controllers() {
  offered=$(cat /sys/fs/cgroup/cgroup.controllers 2> /dev/null) || offered=
  missing=
  for controller in pids memory cpu; do
    case " $offered " in *" $controller "*) ;; *) missing="$missing $controller" ;; esac
  done
  echo "${missing# }"
}
MISSING=$(no_controllers)
if [ "${SYSTEMD:-0}" -lt 254 ]; then
  rm -f /etc/systemd/system/hatchling.service.d/cgroup.conf
  say "systemd $SYSTEMD has no DelegateSubgroup: cells run without a cgroup of their own (README, Cell limits)"
elif [ -n "$MISSING" ]; then
  rm -f /etc/systemd/system/hatchling.service.d/cgroup.conf
  say "this machine's cgroups offer no $MISSING controller: cells are held by process limits alone, with nothing bounding a cell's memory or CPU as a whole (README, Cell limits). doctor says so too"
else
  mkdir -p /etc/systemd/system/hatchling.service.d
  install -D -m 644 "$PACKAGING/systemd/hatchling-cgroup.conf" /etc/systemd/system/hatchling.service.d/cgroup.conf
fi
install -D -m 644 "$PACKAGING/systemd/hatchling-host@.service" /etc/systemd/system/hatchling-host@.service
systemctl daemon-reload

# Calls (WO-049). A setting that's there is the owner's: one left empty keeps
# calls off. What hears and what speaks each need a cgroup of their own: with
# none the broker makes no calls, and all else works.
if [ -n "$SPEECH" ]; then
  added=
  if ! grep -q '^[[:space:]]*HATCHLING_SPEECH=' "$ENV"; then
    add_speech
    added=1
  fi
  if [ ! -f /etc/systemd/system/hatchling.service.d/cgroup.conf ] && ! grep -q '^[[:space:]]*HATCHLING_CELL_CGROUP=' "$ENV"; then
    say "no calls on this machine: what hears and speaks needs a cgroup of its own"
  elif [ -n "$added" ] && [ -n "$WINDOWS_SETUP" ]; then
    say "to talk with Hatchling, open Turn on voice in the Start menu (796 MB)"
  elif [ -n "$added" ]; then
    say "to talk with Hatchling, get its voices (796 MB): sudo hatchling-broker voice on"
  fi
elif [ -e /usr/local/bin/hatchling-speech ]; then
  say "$FROM has no hatchling-speech, so the one that's here stays. It's another version's: if a call fails, install one built with these programs"
else
  say "no calls: $FROM has no hatchling-speech, which hears and speaks"
fi

if [ -z "$(ls -A /var/lib/hatchling/vault)" ]; then
  say "sealing the vault"
  (set -a; . "$ENV"; set +a; /usr/local/bin/hatchling-broker migrate-vault)
fi

if [ -n "$RESUME_LOCAL" ]; then
  [ -z "$RENAMED" ] || say "$RENAMED"
  /usr/local/bin/hatchling-broker use-local --model "$MODEL" --endpoint "$ENDPOINT" --no-restart \
    || fail "the local model wasn't set up, and nothing was started: run this again"
fi

# A hosted model: its settings, all agreeing, and its key in the vault,
# asked for here, by use-hosted. A configuration kept from a local install
# keeps its local model, to switch back to in the app.
if [ -n "$HOSTED" ]; then
  say "setting up $HOSTED: it asks for the key at its own prompt (paste it, and press Enter)"
  if [ -n "$MODEL" ]; then
    /usr/local/bin/hatchling-broker use-hosted "$HOSTED" --model "$MODEL" --no-restart \
      || fail "the hosted model wasn't set up, and nothing was started: run this again"
  else
    /usr/local/bin/hatchling-broker use-hosted "$HOSTED" --no-restart \
      || fail "the hosted model wasn't set up, and nothing was started: run this again"
  fi
fi

# Each other provider asked for, set up beside the model used, with its key
# in the vault, for the owner to switch to. Its key is asked for only at a
# terminal: a key piped in is the model used's, and use-hosted reads none
# when the vault holds that one already, so a later read would seal it for
# another provider's host.
ADDED=
for provider in $ALSO; do
  ADDED="$ADDED $provider"
  if [ -t 0 ]; then
    say "setting up $provider beside it, to switch to: it asks for the key at its own prompt (paste it, and press Enter)"
    /usr/local/bin/hatchling-broker use-hosted "$provider" --add --no-restart
  else
    say "setting up $provider beside it, to switch to, with its key in the vault already"
    /usr/local/bin/hatchling-broker use-hosted "$provider" --add --no-restart < /dev/null
  fi || fail "$provider wasn't set up beside it, and nothing was started: run this again in a terminal, to type its key, or without --add $provider, and set it up after with: sudo hatchling-broker use-hosted $provider --add"
done

# The model's room: an agent's prompt, its tools and a working history
# fill a small window fast, and a thinking model's answer takes more. A
# local Ollama service gets the largest window the model fits the GPU
# with, of 65,536 and 32,768 (or OLLAMA_CONTEXT, when it's given), unless
# it has as much already; anything else is left as it is, and doctor says
# what it finds.
DROP_IN=/etc/systemd/system/ollama.service.d/zz-hatchling-context.conf
# Loads the model once (only Ollama loads one this way), so its fit can be
# asked and the first answer doesn't wait for it.
load_model() {
  command -v curl > /dev/null || return 1
  curl -q --noproxy '*' -fsS -m 300 -o /dev/null "http://$HOSTPORT/api/generate" -H 'Content-Type: application/json' \
    -d "{\"model\":\"$MODEL\",\"keep_alive\":\"10m\"}" 2> /dev/null
}
# Gives Ollama a window of $1 tokens, through the drop-in, and waits for it
# to listen again.
set_window() {
  mkdir -p "$(dirname "$DROP_IN")"
  printf '[Service]\nEnvironment=OLLAMA_CONTEXT_LENGTH=%s\n' "$1" > "$DROP_IN"
  systemctl daemon-reload
  systemctl restart ollama.service
  tries=0
  until ss -Htln "sport = :${HOSTPORT##*:}" | grep -q .; do
    tries=$((tries + 1))
    [ "$tries" -le 30 ] || fail "Ollama didn't come back after its window was set: see journalctl -u ollama, or remove $DROP_IN"
    sleep 1
  done
}
ollama_room() {
  [ "$OLLAMA_CONTEXT" != 0 ] || return 0
  if ! systemctl cat ollama.service > /dev/null 2>&1; then
    say "no Ollama service here: give the model's server a window of 65536 tokens if the model fits the GPU with it, else 32768 (docs/install.md, \"Give the model room\")"
    return 0
  fi
  now=$(systemctl show ollama.service -p Environment --value | tr ' ' '\n' | sed -n 's/^OLLAMA_CONTEXT_LENGTH=//p' | tail -n 1)
  case "$now" in ''|*[!0-9]*) now= ;; esac
  if [ -n "$OLLAMA_CONTEXT" ]; then
    if [ -n "$now" ] && [ "$now" -ge "$OLLAMA_CONTEXT" ]; then
      say "Ollama gives models a $now-token window: kept"
      return 0
    fi
    set_window "$OLLAMA_CONTEXT"
    say "gave Ollama a $OLLAMA_CONTEXT-token window (it had ${now:-its default}): $DROP_IN, which removing undoes"
    return 0
  fi
  # Ours is ours to resize; anyone else's of 32,768 or more is theirs.
  ours=
  grep -qs "^Environment=OLLAMA_CONTEXT_LENGTH=$now\$" "$DROP_IN" && ours=1
  if [ -n "$now" ] && { [ "$now" -ge 65536 ] || { [ -z "$ours" ] && [ "$now" -ge 32768 ]; }; }; then
    say "Ollama gives models a $now-token window: kept"
    return 0
  fi
  say "sizing $MODEL's window to this machine: loading it at 65536 tokens"
  for window in 65536 32768; do
    set_window "$window"
    fit=unknown
    load_model && fit=$(/usr/local/bin/hatchling-broker model-fit "$ENDPOINT" "$MODEL" 2> /dev/null || echo unknown)
    if [ "$fit" = gpu ]; then
      say "gave Ollama a $window-token window: $MODEL fits on the GPU with it ($DROP_IN, which removing undoes)"
      return 0
    fi
    if [ "$window" = 65536 ]; then
      case "$fit" in
        cpu) say "at 65536 tokens $MODEL doesn't fit on the GPU: trying 32768" ;;
        *) say "Ollama doesn't say how $MODEL fits at 65536 tokens: trying 32768, to be safe" ;;
      esac
    fi
  done
  say "gave Ollama a 32768-token window ($DROP_IN, which removing undoes): $MODEL runs partly on the CPU even so, or Ollama doesn't say how it fits"
}
[ -n "$HOSTED$KEEP_MODEL" ] || ollama_room

# The model, loaded once now: doctor sees how it fits on this machine, and
# the first answer doesn't wait for it. Only Ollama loads a model this
# way; another server's refusal is said, and doctor checks it anyway.
if [ -z "$HOSTED$KEEP_MODEL" ] && command -v curl > /dev/null; then
  say "loading $MODEL, so doctor can see how it fits"
  load_model || say "the model's server didn't load $MODEL (not Ollama, or not ready yet): doctor checks it"
fi

# A vault a security key or an authenticator app protects locks at any
# restart, and waits for its owner: an upgrade isn't to call that a
# problem, nor wait for what can't come until they've unlocked it.
KEYED=
if /usr/local/bin/hatchling-broker vault-keyring status 2> /dev/null | grep -Eq "tier (hardware key|TOTP)"; then
  KEYED=1
  systemctl stop hatchling.service
  STOPPED_LOCKED=1
  rm -f /var/lib/hatchling/vault.unlock/unlock.sock
fi

# The agent's room disk is encrypted with cryptsetup: cryptsetup-bin, not
# cryptsetup, which adds boot-time hooks Hatchling doesn't use. Without it
# the agent's computer is off here, and doctor says so; the rest works.
if [ -n "$WINDOWS_ROOM_BUNDLE" ] || [ -x /usr/sbin/cryptsetup ]; then
  :
elif command -v apt-get > /dev/null; then
  say "adding cryptsetup-bin, for the agent's encrypted room disk"
  export DEBIAN_FRONTEND=noninteractive
  apt-get install -y -qq cryptsetup-bin > /dev/null 2>&1 \
    || { apt-get update -qq > /dev/null 2>&1 && apt-get install -y -qq cryptsetup-bin > /dev/null 2>&1; } \
    || say "cryptsetup-bin didn't install, so the agent's computer is off here, and the rest of Hatchling works: sudo apt-get install cryptsetup-bin, then run this again"
else
  say "no apt-get here to add cryptsetup, so the agent's computer is off here, and the rest of Hatchling works: install cryptsetup (/usr/sbin/cryptsetup), then run this again"
fi

if [ -n "$ROOM_RELEASE" ]; then
  missing=
  for file in $ROOM_FILES; do
    [ -f "$FROM/$file" ] || missing="$missing $file"
  done
  if [ -n "$missing" ]; then
    say "the agent's computer's image isn't all in $FROM (no$missing), so it isn't installed, and the agent's computer is off here; the rest of Hatchling works. Put the release's image files beside the rest (get-hatchling.sh does), then run this again"
  elif [ ! -x /usr/sbin/veritysetup ]; then
    say "no veritysetup here to check the agent's computer's image, so it isn't installed, and the agent's computer is off here; the rest of Hatchling works. Install cryptsetup-bin, then run this again"
  else
    say "checking the agent's computer's image against the release"
    room_prepare release
    ROOM_READY=1
  fi
fi

say "checking it can work here"
if ! /usr/local/bin/hatchling-broker doctor --env "$ENV"; then
  fail "fix what doctor found, then run this again: it keeps your configuration"
fi
if [ -n "$WINDOWS_ROOM_BUNDLE$ROOM_READY" ]; then
  say "installing the verified Room image"
  room_publish
fi

say "starting the broker"
systemctl daemon-reload
systemctl enable hatchling.service > /dev/null
TOKEN=/var/lib/hatchling/ui.sock.token
OPERATOR_TOKEN=/var/lib/hatchling/operator.sock.token
token_stamp() {
  [ ! -L "$1" ] && [ -f "$1" ] && [ -s "$1" ] && stat -c '%u:%d:%i:%z' -- "$1" 2> /dev/null
}
previous_ui=$(token_stamp "$TOKEN") || previous_ui=
previous_operator=$(token_stamp "$OPERATOR_TOKEN") || previous_operator=
# Straight after a stop, its control group can still be going, which fails the
# start. systemd tries again by itself, so give that time before saying so.
if ! systemctl restart hatchling.service; then
  tries=0
  until systemctl is-active --quiet hatchling.service; do
    tries=$((tries + 1))
    [ "$tries" -lt 30 ] || fail "the broker didn't start: journalctl -u hatchling.service says why"
    sleep 1
  done
  say "the broker started on its second try"
fi
STOPPED_LOCKED=

# The service becomes active at exec. The host needs both tokens, written
# and handed to the owner by this broker start, before it can serve.
if [ -z "$KEYED" ]; then
  tries=0
  until ui=$(token_stamp "$TOKEN") && operator=$(token_stamp "$OPERATOR_TOKEN") \
    && [ "${ui%%:*}" = "$OWNER" ] && [ "${operator%%:*}" = "$OWNER" ] \
    && [ "$ui" != "$previous_ui" ] && [ "$operator" != "$previous_operator" ]; do
    tries=$((tries + 1))
    [ "$tries" -ne 1 ] || say "waiting for the broker's app tokens"
    [ "$tries" -le 30 ] || fail "the broker didn't prepare the app tokens: see journalctl -u hatchling, and sudo hatchling-broker doctor"
    sleep 1
  done
fi

say "starting the app's host as $OWNER_NAME"
# Before 0.8.0 the host was the owner's own user service. It goes, so the
# system one has its port: through the owner's systemd when that answers,
# and, as it may not (in WSL, WSLg can hide it), by removing its file and
# its enabling link, and stopping a host it left running.
OLD_HOST=/etc/systemd/user/hatchling-host.service
if [ -f "$OLD_HOST" ]; then
  timeout 10 systemctl --user -M "$OWNER_NAME@" disable --now hatchling-host.service > /dev/null 2>&1 || true
  rm -f "$OLD_HOST"
  HOME_DIR=$(getent passwd "$OWNER_NAME" | cut -d: -f6)
  LINK=$HOME_DIR/.config/systemd/user/default.target.wants/hatchling-host.service
  if [ -L "$LINK" ] && [ "$(readlink "$LINK")" = "$OLD_HOST" ]; then rm -f "$LINK"; fi
  pkill -TERM -u "$OWNER" -x hatchling-host 2> /dev/null || true
  say "the app's host is a system service now, hatchling-host@$OWNER_NAME: its old user service is removed"
fi
systemctl enable "hatchling-host@$OWNER_NAME.service" > /dev/null 2>&1
systemctl restart "hatchling-host@$OWNER_NAME.service"

# A broker that stops straight after it starts is started again by systemd,
# and each start writes the app's tokens: the wait above passes over a
# service that keeps stopping. So it's watched past one restart period:
# after the app's host is started, which is started when it always was.
restarts() { systemctl show hatchling.service -p NRestarts --value 2> /dev/null || echo 0; }
started_with=$(restarts)
tries=0
while [ "$tries" -lt 8 ]; do
  tries=$((tries + 1))
  sleep 1
  if [ "$(restarts)" != "$started_with" ] || systemctl is-failed --quiet hatchling.service; then
    fail "the broker keeps stopping after it starts: sudo hatchling-broker doctor says what it can see, and journalctl -u hatchling.service says why"
  fi
done
systemctl is-active --quiet hatchling.service \
  || fail "the broker isn't running: sudo hatchling-broker doctor says what it can see, and journalctl -u hatchling.service says why"

if [ -n "$KEYED" ]; then
  echo
  echo "Hatchling is up to date, and locked: its vault waits for you after every restart. To unlock it:"
  echo "  sudo hatchling-broker unlock"
  exit 0
fi

echo
echo "Hatchling is running, and starts at boot."
if [ -n "$ADDED" ]; then
  echo "Set up to switch to, from your next message:$ADDED. Switch in the app, under Settings, General, Model, or with: hatchling-broker models"
fi
[ -z "$WINDOWS_SETUP" ] || exit 0
# Shown only on a terminal: in a file or a pipe it would be kept, and a log
# sent to get help would hold a key to the agent (#1046).
# The host's own program says it, and only when what serves the port is the
# owner's: with nothing there, or another account's program, it says why not.
if [ -t 1 ] && address=$(env -i /usr/local/bin/hatchling-host url); then
  echo "Open the app in a browser on this machine (the address is a key to your agent: don't share it):"
  echo
  echo "  $address"
  echo
  echo "Each start of the broker makes a new one. To see it again, as $OWNER_NAME:"
elif [ -t 1 ]; then
  echo "Hatchling is installed, but the app can't be opened yet, as said above. Once that's put right, to see its address, as $OWNER_NAME:"
else
  echo "Open the app in a browser on this machine. Its address is a key to your agent, so it isn't written here. To see it, as $OWNER_NAME:"
fi
echo "  hatchling-host url"
