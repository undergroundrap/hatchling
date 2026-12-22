#!/usr/bin/env bash
# The release's files, as the release workflow makes them. See
# docs/releasing.md.
#
#   scripts/release-artifacts.sh build <out dir>  # this machine's target
#   scripts/release-artifacts.sh sbom <out dir>   # every released target
#   scripts/release-artifacts.sh ui <out dir>     # the app, built
#
# build: the released programs, each `<program>-<target>`, and
# `build-info-<target>.txt`, the toolchain that built them. The same commit
# built this way on another machine of the same target, from any directory,
# gives the same bytes, if its linker and C library are the same: a release
# is built by release-build.sh, which runs this in a pinned build root
# (#537). The one path a build leaves in a binary is
# CARGO_HOME's, in the dependencies' panic messages, and it's remapped; the
# checkout's files are named relative to it, so its path never shows. The
# release workflow builds each target twice, on separate runners from
# different paths, and refuses to release unless the two agree. It needs
# the pinned toolchain (rust-toolchain.toml) and cargo-auditable, which
# embeds each binary's dependency list in a section of its own (`cargo
# audit bin` reads it).
#
# sbom: a CycloneDX SBOM per program and target, `<program>-<target>.cdx.json`:
# the crates it's built from, as Cargo.lock pins them, and the C toolchain
# it's built with, as release-build.sh pins it. It needs cargo-cyclonedx
# and Python.
#
# ui: the app, built from frontend/ as `npm run build` builds it, in
# `hatchling-ui.tar.gz`: the static files `hatchling-host` serves
# (HATCHLING_HOST_UI), under `ui/`. Its entries are sorted, dated 0 and
# owned by 0, and gzip records no name or time, so the same commit gives
# the same bytes. It needs Node 22 and npm; the app's only dependency is
# TypeScript, which builds it.
set -euo pipefail
case "${1:-}" in -h | --help) sed -n '2,/^set -euo/{/^#/s/^# \{0,1\}//p}' "$0"; exit 0 ;; esac
[ $# = 2 ] && { [ "$1" = build ] || [ "$1" = sbom ] || [ "$1" = ui ]; } \
  || { echo "usage: scripts/release-artifacts.sh build|sbom|ui <out dir>" >&2; exit 64; }
mode=$1
mkdir -p "$2"
out=$(cd "$2" && pwd -P)
cd "$(dirname "$0")/.."

# The released programs, as package:program, and the released targets.
PROGRAMS="hatchling-broker:hatchling-broker hatchling-agent:hatchling-agent
hatchling-host:hatchling-host hatchling-browser:hatchling-browser hatchling-runtime:hatchling"
# The speech program (WO-049) is a workspace of its own, speech/, which asks for
# a newer Rust than the rest does.
SPEECH=hatchling-speech
TARGETS="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu"

if [ "$mode" = ui ]; then
  (cd frontend && npm ci --no-audit --no-fund && npm run build)
  rm -rf "$out/ui" && cp -R frontend/dist "$out/ui"
  (cd "$out" && tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
    -cf - ui | gzip -n -9 > hatchling-ui.tar.gz)
  rm -rf "$out/ui"
  ls -l "$out/hatchling-ui.tar.gz"
  exit 0
fi

if [ "$mode" = sbom ]; then
  built_with=$(mktemp)
  trap 'rm -f -- "$built_with"' EXIT
  for target in $TARGETS; do
    case $target in x86_64-*) arch=amd64 ;; aarch64-*) arch=arm64 ;; esac
    bash scripts/release-build.sh built-with "$arch" > "$built_with"
    for manifest in Cargo.toml speech/Cargo.toml; do
      cargo cyclonedx --manifest-path "$manifest" --format json --spec-version 1.5 --describe binaries \
        --target "$target" --target-in-filename
    done
    for entry in $PROGRAMS "$SPEECH:$SPEECH"; do
      program=${entry##*:}
      from=crates/${entry%%:*}
      [ "$program" != "$SPEECH" ] || from=speech
      mv "$from/${program}_bin_${target}.cdx.json" "$out/$program-$target.cdx.json"
      python3 -I scripts/release-sbom-built-with.py "$out/$program-$target.cdx.json" "$built_with"
    done
    find crates speech -name '*.cdx.json' -delete
  done
  # Every SBOM is of the lockfiles' crates: one that resolved others is wrong.
  git diff --exit-code Cargo.lock speech/Cargo.lock
  ls -l "$out"
  exit 0
fi

cargo_home=$(cd "${CARGO_HOME:-$HOME/.cargo}" && pwd -P)
target=$(rustc -vV | sed -n 's/^host: //p')
case " $TARGETS " in *" $target "*) ;; *) echo "$target isn't a released target" >&2; exit 1 ;; esac
packages=()
for entry in $PROGRAMS; do packages+=(-p "${entry%%:*}"); done

# Linked by gcc's own linker, GNU ld: for x86_64, Rust's default is the lld
# that comes with it, and the pinned one is the build root's.
export RUSTFLAGS="--remap-path-prefix=$cargo_home=/cargo -Clinker=gcc"
# A release build, in the pinned build root: `--version` says so, with the
# commit, and the build fails on a checkout with changes
# (crates/hatchling-broker/build.rs). Anywhere else, it's a source build.
if [ -n "${HATCHLING_BUILD_ROOT:-}" ]; then export HATCHLING_BUILD=release; fi
built=$(realpath -m -- "${CARGO_TARGET_DIR:-target}")
cargo auditable build --release --locked "${packages[@]}" --bins
cargo auditable build --release --locked --manifest-path speech/Cargo.toml --target-dir "$built/speech" --bins

for entry in $PROGRAMS "$SPEECH:$SPEECH"; do
  program=${entry##*:}
  from=$built/release
  [ "$program" != "$SPEECH" ] || from=$built/speech/release
  install -m 755 "$from/$program" "$out/$program-$target"
  made_by=$(readelf -p .comment "$out/$program-$target")
  case $made_by in
    *LLD*) echo "$program was linked by Rust's own linker, not GNU ld" >&2; exit 1 ;;
    *GCC:*) ;;
    *) echo "$program doesn't say what made it" >&2; exit 1 ;;
  esac
  # Its list of crates, which `cargo audit bin` reads, is in it.
  readelf -SW "$out/$program-$target" | grep ' \.dep-v0 ' > /dev/null \
    || { echo "$program doesn't hold its list of crates" >&2; exit 1; }
done

# What built them, so a mismatch between two builds can be traced, and a
# rebuild can match them.
{
  echo "commit: $(git rev-parse HEAD)"
  echo "target: $target"
  echo "build root: ${HATCHLING_BUILD_ROOT:-none, this machine}"
  rustc -vV
  cargo -V
  cc --version | head -1
  ld --version | head -1
  # In the build root, the packages the programs' C files come from.
  if [ -n "${HATCHLING_BUILD_ROOT:-}" ]; then
    dpkg-query -W -f='${Package} ${Version}\n' binutils gcc-12 libc6-dev libgcc-12-dev
  fi
  # The newest glibc symbol version each program needs: the oldest glibc
  # it runs on.
  for entry in $PROGRAMS "$SPEECH:$SPEECH"; do
    program=${entry##*:}
    needs=$(objdump -p "$out/$program-$target" | grep -o 'GLIBC_[A-Z0-9_.]*' | sort -uV | tail -1)
    echo "$program needs glibc ${needs#GLIBC_}"
  done
} > "$out/build-info-$target.txt"
cat "$out/build-info-$target.txt"
