# Evidence: the Room image takes Node 24.24.0 and Debian's 2026-12-17 fixes (#1291)

What was found, how the new pins were derived, and what proves them, for
[#1291](https://github.com/undergroundrap/hatchling/issues/1291), found by
the v0.13.0 release security checklist's read of the Room image.

| | |
|---|---|
| Base | `main` at `17826af1` |
| Date | 2026-12-17 (UTC) |
| Method | [the 2026-11-22 record](room-image-snapshot-20261122.md)'s |

## The problem

| Source | In the image | Fixed in |
|---|---|---|
| Node | 24.22.3 | 24.24.0, a security release of 2026-12-09 |
| glibc | `2.41-12+deb13u5` | `2.41-12+deb13u6` |
| shadow | `1:4.17.4-2+deb13u1` | `1:4.17.5-0+deb13u1` |

## The new pins

Snapshot `20261217T170000Z`. Its `trixie` index is the point release's, dated
2026-11-21 09:15:44 UTC, so its pin stands; its `trixie-security` index is
dated 2026-12-17 16:56:29 UTC. Each `main/binary-amd64/Packages.xz` was
checked against its `InRelease`'s SHA-256, and `trixie-security`'s holds
`libc6` `2.41-12+deb13u6` and `passwd` `1:4.17.5-0+deb13u1`.

| Pin in `scripts/room-image.sh` | Was | Now |
|---|---|---|
| `snapshot` | `20261207T000000Z` | `20261217T170000Z` |
| `epoch` (the snapshot's time) | `1796601600` | `1797526800` |
| `trixie-security` `InRelease` | `8e63810b…` | `67fefe5cc3f09cc3e19186c56938179d125c57105492ddcdeef6a066b9fa0c3e` |
| `libc6-dev` | `2.41-12+deb13u5` | `2.41-12+deb13u6` |
| `libc.a` | `c2cf5fc8…` | `5450b7b306c09f265deefdda05976d697bff2a6e1d699cf7fcabb8910be282f4` |
| `node_version` | `24.22.3` | `24.24.0` |
| Node's archive | `4f2b175a…` | `e18f625c59096773a08eabc889e41a9b44a265478ca3ad36441b66f8216dde17`, from its `SHASUMS256.txt` |

`rcrt1.o`, `crti.o` and `crtn.o` hash the same in `+deb13u6`; `gcc-14`,
`libgcc-14-dev` and `binutils-x86-64-linux-gnu` are the same `.deb` in both
snapshots, so their files' pins stand.

**The method reproduces the old pins.** The same fetch at
`20261207T000000Z` gives both `InRelease` pins in use until now, and the same
extraction of `libc6-dev` `+deb13u5` gives all four of its file pins.

The hashes pin what was fetched; they don't vouch for it. The build's APT
checks each index's signature against Debian's keyring. Node's archive is
pinned to the hash in its `SHASUMS256.txt`, whose signature the review checked
against its signer's key in `nodejs/release-keys`.

## The review

A fresh-context review fetched everything again with a script of its own. Each
pin matched, the old ones among them. It found one fault, the date of Node's
release in this record, which is corrected.

## What proves it

The sandbox can't build the image. The proof is CI on the pull request, which
runs the `release` workflow because it changes `scripts/room-image.sh`: the
supervisor built twice from the new snapshot's toolchain, the image built
twice and compared byte for byte, mounted read-only through dm-verity with
tampered and missing images refused, and the Windows setup built with it.
