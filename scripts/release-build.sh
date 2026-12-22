#!/usr/bin/env bash
# Build the released programs for this machine's target (#537), inside a
# build root made from a pinned Debian 12 snapshot. The linker, the C
# library and the C startup objects that end up in a program are the
# snapshot's, not the build machine's, so any machine of the target gives
# the same bytes, now or later. Rust is the pinned toolchain, read-only.
#
#   sudo scripts/release-build.sh OUT_DIR BUILD_USER RUST_SYSROOT CARGO_HOME CARGO_AUDITABLE
#   scripts/release-build.sh built-with amd64|arm64   # the C packages, as pinned
#
# Debian 12's glibc is 2.36, and every program must run on 2.34 and later
# (Debian 12, Ubuntu 22.04, RHEL 9): one that needs a newer symbol is
# refused. CARGO_AUDITABLE is a static build of cargo-auditable, so it runs
# in the root whatever machine built it.
#
# Runs as root from a clone, to make the build root and its mounts. Cargo
# never runs as root: the crates are fetched on the host as BUILD_USER (the
# one step with a network), then built in the root as BUILD_USER
# (in-build-root.sh). Needs mmdebstrap and debian-archive-keyring.
set -euo pipefail
export LC_ALL=C TZ=UTC
umask 022

snapshot=20261217T170000Z
suite=bookworm
oldest_glibc=2.34
sources=(
    "deb [check-valid-until=no] https://snapshot.debian.org/archive/debian/$snapshot/ $suite main"
    "deb [check-valid-until=no] https://snapshot.debian.org/archive/debian-security/$snapshot/ $suite-security main"
)

die() { echo "release build: $*" >&2; exit 1; }

# The packages a program's C parts come from, pinned: a build root that
# differs is refused, and the SBOMs name them (release-artifacts.sh sbom).
built_with() {
    local binutils
    case $1 in
        amd64) binutils='binutils-x86-64-linux-gnu' ;;
        arm64) binutils='binutils-aarch64-linux-gnu' ;;
        *) die "no released target is $1" ;;
    esac
    printf '%s\t%s\t'"$1"'\n' "$binutils" 2.40-2 gcc-12 12.2.0-14+deb12u1 \
        libc6-dev 2.36-9+deb12u15 libgcc-12-dev 12.2.0-14+deb12u1
}
if [[ ${1:-} == built-with ]]; then
    [[ $# == 2 ]] || die 'usage: release-build.sh built-with amd64|arm64'
    built_with "$2"
    exit 0
fi

# The signed indexes APT used, checked before any package script runs. They
# name each architecture's packages by digest, so they pin them all.
if [[ ${1:-} == check-debian-indexes ]]; then
    cd "${2:?missing Debian bootstrap root}/var/lib/apt/lists"
    sha256sum --check --strict <<END
77737fa4b34f2693e982cc9ee35736816c35a7778fc2d326cc1bbf5b301fe1aa  snapshot.debian.org_archive_debian_${snapshot}_dists_${suite}_InRelease
c52d9f9bbbd9fb4885c5e6f77c40109a09e70175d9872eb28b4f3dc5ff100e31  snapshot.debian.org_archive_debian-security_${snapshot}_dists_${suite}-security_InRelease
END
    exit 0
fi

[[ $# == 5 && $EUID == 0 ]] || die 'usage: sudo release-build.sh OUT_DIR BUILD_USER RUST_SYSROOT CARGO_HOME CARGO_AUDITABLE'
out=$(realpath -m -- "$1")
user=$2
sysroot=$(realpath -e -- "$3")
cargo_home=$(realpath -e -- "$4")
auditable=$(realpath -e -- "$5")
repo=$(realpath -e -- "$(dirname -- "$0")/..")
uid=$(id -u -- "$user")
gid=$(id -g -- "$user")
[[ $uid != 0 ]] || die 'the build user must not be root'
[[ -x $sysroot/bin/rustc && -x $sysroot/bin/cargo ]] || die "no Rust toolchain at $sysroot"
[[ $(stat -c %u -- "$cargo_home") == "$uid" ]] || die "CARGO_HOME must be the build user's"
[[ -d $repo/.git ]] || die 'it builds a clone: the programs name its commit'
case $(uname -m) in
    x86_64) arch=amd64 ;;
    aarch64) arch=arm64 ;;
    *) die "$(uname -m) isn't a released target" ;;
esac
# shellcheck source=scripts/in-build-root.sh
. "$repo/scripts/in-build-root.sh"

tmp=$(mktemp -d)
trap 'umount -R -- "$tmp/root" 2>/dev/null || true; rm -rf --one-file-system -- "$tmp"' EXIT
install -d -o "$uid" -g "$gid" -- "$tmp/target"

RELEASE_BUILD_SCRIPT=$repo/scripts/release-build.sh
export RELEASE_BUILD_SCRIPT
# shellcheck disable=SC2016
mmdebstrap --quiet --mode=root --variant=minbase --architectures="$arch" \
    --keyring=/usr/share/keyrings/debian-archive-keyring.gpg \
    --aptopt='APT::Install-Recommends "false"' --aptopt='Acquire::Retries "3"' \
    --extract-hook='bash "$RELEASE_BUILD_SCRIPT" check-debian-indexes "$1"' \
    --include=gcc,libc6-dev,binutils,git "$suite" "$tmp/root" "${sources[@]}"
built_with "$arch" > "$tmp/built-with"
# shellcheck disable=SC2016
cut -f 1 "$tmp/built-with" | xargs dpkg-query --admindir="$tmp/root/var/lib/dpkg" -W \
    -f='${Package}\t${Version}\t${Architecture}\n' | diff "$tmp/built-with" - ||
    die "the build root's C toolchain isn't the pinned one"
install -m 0755 -- "$auditable" "$tmp/root/usr/local/bin/cargo-auditable"

# The toolchain the repository pins, and no other.
channel=$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$repo/rust-toolchain.toml")
found=$(runuser -u "$user" -- env -i "$sysroot/bin/rustc" --version)
[[ -n $channel && $found == "rustc $channel ("* ]] || die "Rust at $sysroot is $found, not the pinned $channel"

# The crates, on the host: the only step with a network.
for manifest in Cargo.toml speech/Cargo.toml; do
    runuser -u "$user" -- env -i PATH="$sysroot/bin:/usr/bin:/bin" HOME="$tmp" LC_ALL=C CARGO_HOME="$cargo_home" \
        RUSTC="$sysroot/bin/rustc" "$sysroot/bin/cargo" fetch --locked --manifest-path "$repo/$manifest" > /dev/null
done

in_build_root "$tmp/root" "$repo" "$sysroot" "$cargo_home" "$tmp/target" "$uid" "$gid" \
    PATH=/rust/bin:/usr/local/bin:/usr/bin:/bin CARGO_NET_OFFLINE=true CARGO_TARGET_DIR=/target \
    HATCHLING_BUILD_ROOT="Debian $suite $snapshot" \
    bash /hatchling/scripts/release-artifacts.sh build /target/out

info=$(echo "$tmp"/target/out/build-info-*.txt)
said=0
while read -r program version; do
    [[ $version =~ ^[0-9]+(\.[0-9]+)+$ ]] || die "$program needs glibc '$version', which isn't a version"
    [[ $(printf '%s\n%s\n' "$version" "$oldest_glibc" | sort -V | tail -1) == "$oldest_glibc" ]] ||
        die "$program needs glibc $version: newer than $oldest_glibc, the oldest Hatchling runs on"
    said=$((said + 1))
done < <(sed -n 's/^\(.*\) needs glibc \(.*\)$/\1 \2/p' "$info")
built=("$tmp"/target/out/hatchling*)
[[ $said -gt 0 && $said == "${#built[@]}" ]] || die "$said of ${#built[@]} programs say which glibc they need"

install -d -o "$uid" -g "$gid" -- "$out"
install -m 0755 -o "$uid" -g "$gid" -- "$tmp"/target/out/hatchling* "$out/"
install -m 0644 -o "$uid" -g "$gid" -- "$info" "$out/"
