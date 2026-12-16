# shellcheck shell=bash
# Sourced by the release's builds that run inside a pinned Debian build
# root: room-supervisor-build.sh (#517) and release-build.sh (#537).
#
#   in_build_root ROOT REPO RUST_SYSROOT CARGO_HOME TARGET UID GID COMMAND...
#
# Runs COMMAND (an `env` assignment or more may come first) in ROOT as
# UID:GID, with no network, its own mount and pid namespaces and no
# privileges to gain. In ROOT, REPO is /hatchling and the Rust toolchain
# /rust, both read-only; CARGO_HOME is /cargo, and TARGET, where the build
# goes, /target. Root calls it, in a mount the caller removes.
in_build_root() {
    local root=$1 dir
    for dir in hatchling rust cargo target tmp; do install -d -- "$root/$dir"; done
    # shellcheck disable=SC2016 # the inner shell expands them
    unshare --mount --net --pid --fork --propagation private bash -euo pipefail -c '
        root=$1 repo=$2 sysroot=$3 cargo=$4 target=$5 uid=$6 gid=$7
        shift 7
        ro() {
            mount --bind -- "$1" "$2"
            mount -o remount,bind,ro,nosuid,nodev -- "$2"
        }
        ro "$repo" "$root/hatchling"
        ro "$sysroot" "$root/rust"
        # Cargo keeps its package lock in CARGO_HOME: the build user'"'"'s own, fresh.
        mount --bind -o nosuid,nodev -- "$cargo" "$root/cargo"
        mount --bind -o nosuid,nodev -- "$target" "$root/target"
        mount -t tmpfs -o mode=1777,nosuid,nodev,noexec tmpfs "$root/tmp"
        mount -t proc -o nosuid,nodev,noexec proc "$root/proc"
        : > "$root/dev/null"
        mount --bind -- /dev/null "$root/dev/null"
        # Tried as the build will be, from inside: outside it, the build user
        # cannot reach the root at all.
        if chroot "$root" setpriv --reuid="$uid" --regid="$gid" --clear-groups touch /hatchling/.writable 2>/dev/null; then
            rm -f -- "$root/hatchling/.writable"
            echo "build root: the source is writable in it" >&2
            exit 1
        fi
        exec chroot "$root" setpriv --reuid="$uid" --regid="$gid" --clear-groups --no-new-privs --bounding-set=-all \
            env -i PATH=/rust/bin:/usr/bin:/bin HOME=/tmp LC_ALL=C TZ=UTC TMPDIR=/tmp CARGO_HOME=/cargo \
            RUSTC=/rust/bin/rustc "$@"
    ' _ "$@"
}
