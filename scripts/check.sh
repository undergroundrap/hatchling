#!/usr/bin/env bash
# The single gate: run by CI and by the pre-push hook.
# If this is green locally, CI must be green.
#
#   bash scripts/check.sh                            # the gate
#   HATCHLING_ROOT_PASS=1 bash scripts/check.sh      # the root pass
#   HATCHLING_ROOM_IMAGE=1 bash scripts/check.sh     # the Room image proof
set -euo pipefail
# It takes no argument, and changes nothing when given one (#1274).
case "$*" in
    "") ;;
    -h | --help) sed -n '2,/^set -euo/{/^#/s/^# \{0,1\}//p}' "$0"; exit 0 ;;
    *) echo "usage: $0 (no arguments; --help says what it does)" >&2; exit 64 ;;
esac
cd "$(dirname "$0")/.."

if [ "${HATCHLING_ROOT_PASS:-}" = 1 ] && [ "${HATCHLING_ROOM_IMAGE:-}" = 1 ]; then
    echo "error: HATCHLING_ROOT_PASS and HATCHLING_ROOM_IMAGE each run alone: run this once with each."
    exit 1
fi

# The root pass (WO-015): CI's "cells as root" job, the cell suites run as
# root. It needs sudo and the README's users; see scripts/root-pass.sh.
if [ "${HATCHLING_ROOT_PASS:-}" = 1 ]; then
    echo "==> the root pass"
    exec bash scripts/root-pass.sh
fi

# The Room image proof (#1212): what CI's "room image" and "reproducible
# room image and kernel proof" jobs do. It needs sudo, the network and the
# image's build tools, and says which one is missing; see
# scripts/room-image-proof.sh.
if [ "${HATCHLING_ROOM_IMAGE:-}" = 1 ]; then
    echo "==> the Room image proof"
    exec bash scripts/room-image-proof.sh
fi

for tool in cargo-nextest cargo-deny python3; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: $tool is not installed: see CONTRIBUTING.md, Setting up."
        exit 1
    fi
done

echo "==> cargo fmt --check"
cargo fmt --all -- --check

echo "==> cargo clippy (-D warnings)"
cargo clippy --workspace --all-targets --all-features -- -D warnings

echo "==> cargo build"
# The end-to-end tests spawn the real binaries; `cargo test` alone does
# not build every binary they need, so build first on every gate run.
cargo build --workspace --locked

echo "==> cargo nextest run"
# Each test in a process of its own, and the test binaries at once: cargo
# test ran the binaries one after another. The same tests either way (the
# custom harnesses answer nextest's listing); .config/nextest.toml bounds
# a test that hangs.
cargo nextest run --workspace --locked

echo "==> cargo test --doc"
# nextest doesn't run doc tests.
cargo test --workspace --locked --doc

echo "==> the Room image probe's readiness check"
# The probe runs only where a Room image is built, so what it accepts from
# a supervisor is held here to what this build's supervisor says (#1211).
python3 scripts/test_room_image_startup.py

echo "==> hatchling-dev seed-check"
# Binary-only audit: pins Python<->Rust hash-scheme equivalence on a
# fixed fixture (scripts/gen_seed_fixture.py). It reads no live-tree
# files, so work orders that touch seeded files cannot break it — and
# it must not run as a unit test, because under cargo-mutants the tree
# is deliberately mutated.
cargo run -p hatchling-dev --locked -- seed-check

echo "==> cargo deny check"
cargo deny check

echo "gate: green"
