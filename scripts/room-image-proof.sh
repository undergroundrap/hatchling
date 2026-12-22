#!/usr/bin/env bash
# The Room image proof (#1212): two builds of the Room's system image are
# the same bytes, and the image mounts, starts and runs its programs.
#
#   bash scripts/room-image-proof.sh                  build the image twice, then prove it
#   bash scripts/room-image-proof.sh BUILD_A BUILD_B  prove two builds made already
#
# CI's "reproducible room image and kernel proof" job runs the second form
# on builds from two machines. `HATCHLING_ROOM_IMAGE=1 bash
# scripts/check.sh` runs the first, where both builds are this machine's:
# a difference only another machine would make still shows in CI alone.
#
# Run it as yourself. It uses sudo for what needs root (the build roots, the
# mounts, the kernel's verity devices), and cargo never runs as root. The
# builds take several GB under /var/tmp, removed at the end, and need the
# network. Everything it mounts is in mount namespaces of its own, and the
# verity devices it opens it closes.
set -euo pipefail
export LC_ALL=C
# Where veritysetup and modinfo are, which not every user's PATH has.
export PATH=$PATH:/usr/sbin:/sbin

usage() { echo 'usage: room-image-proof.sh [BUILD_A BUILD_B] (as yourself, with sudo)' >&2; exit 64; }
case ${1:-} in -h | --help) sed -n '2,/^set -euo/{/^#/s/^# \{0,1\}//p}' "$0"; exit 0 ;; esac
[[ $# == 0 || $# == 2 ]] || usage
[[ $EUID != 0 ]] || usage
builds=()
for dir in "$@"; do builds+=("$(realpath -e -- "$dir")"); done
cd "$(dirname "$0")/.."

# What's missing, all of it at once.
missing=()
[[ $(uname -sm) == 'Linux x86_64' ]] || missing+=('x86_64 Linux: the image is built for nothing else')
need() {
    local package=$1 tool
    shift
    for tool in "$@"; do
        command -v "$tool" > /dev/null || missing+=("$tool ($package)")
    done
}
need sudo sudo
need cryptsetup-bin veritysetup
need util-linux unshare setpriv findmnt
need python3 python3
need 'the pinned Rust toolchain, from rustup' cargo rustc
need build-essential cc
if [[ ${#builds[@]} == 0 ]]; then
    need mmdebstrap mmdebstrap
    need squashfs-tools mksquashfs
    need binutils readelf
    need xz-utils xz
    need curl curl
    need util-linux runuser
    [[ -e /usr/share/keyrings/debian-archive-keyring.gpg ]] ||
        missing+=('/usr/share/keyrings/debian-archive-keyring.gpg (debian-archive-keyring)')
fi
# One built into the kernel may have no /sys/module entry.
in_kernel() { [[ -d /sys/module/$1 ]] || modinfo "$1" > /dev/null 2>&1; }
in_kernel dm_verity || missing+=('dm_verity, in the kernel or as a module')
grep -qw squashfs /proc/filesystems 2> /dev/null || in_kernel squashfs ||
    missing+=('squashfs, in the kernel or as a module')
if [[ ${#missing[@]} -gt 0 ]]; then
    echo 'error: the Room image proof needs, and this machine lacks:' >&2
    printf '  - %s\n' "${missing[@]}" >&2
    echo 'See CONTRIBUTING.md, "The Room image proof".' >&2
    exit 1
fi

# First, as it takes the least: the test that runs the image's programs.
echo '==> build the test of the programs'
proof=$(cargo test -q --locked -p hatchling-sys --test room_image_tools --no-run --message-format=json |
    grep -o '"executable":"[^"]*room_image_tools[^"]*"' | tail -1 | cut -d'"' -f4)
[[ -x $proof ]] || { echo 'error: cargo built no room_image_tools test' >&2; exit 1; }

if [[ ${#builds[@]} == 0 ]]; then
    # On disk, not in a /tmp that may be memory; root's build steps and the
    # unprivileged ones they start both pass through it.
    work=$(mktemp -d /var/tmp/hatchling-room-proof.XXXXXXXX)
    # sudo may ask again by the end, and nobody may be there to answer.
    trap 'sudo rm -rf --one-file-system -- "$work" || echo "left behind, some of it root'"'"'s: $work" >&2' EXIT
    chmod 0755 "$work"
    mkdir "$work/cargo" "$work/tmp"
    sysroot=$(rustc --print sysroot)
    for copy in a b; do
        echo "==> the Room's supervisor and image, build $copy"
        sudo TMPDIR="$work/tmp" bash scripts/room-supervisor-build.sh \
            "$work/supervisor-$copy" "$(id -un)" "$sysroot" "$work/cargo"
        sudo TMPDIR="$work/tmp" bash scripts/room-image.sh build \
            "$work/build-$copy" "$work/supervisor-$copy/hatchling-room"
        builds+=("$work/build-$copy")
    done
fi

echo '==> the two builds are the same'
bash scripts/room-image.sh compare "${builds[@]}"
echo '==> the image mounts, its supervisor starts, and a changed image is refused'
sudo unshare --mount --net --propagation private bash scripts/room-image-probe.sh "${builds[0]}"
echo '==> an installer publishes it offline, from its manifest'
sudo bash scripts/room-installer-proof.sh "${builds[0]}"
echo "==> the image's programs run under the Room's profile"
# The image's own programs at everyday work, started as the Room's launcher
# starts them. A change to the image or to the profile that ends one of
# them fails here.
sudo bash scripts/room-image-tools-proof.sh "${builds[0]}" "$proof"
echo 'room image proof: green'
