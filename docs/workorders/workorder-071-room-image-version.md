# WO-071: The Room image names the requests it knows, and one older than the broker is named

**Status:** IN-PROGRESS
**Area:** `crates/hatchling-core/src/room.rs`, `crates/hatchling-room/src/bin/hatchling-room.rs`, `crates/hatchling-broker/src/room_session.rs`, the install paths
**Issue:** [#1209](https://github.com/undergroundrap/hatchling/issues/1209), from [#967](https://github.com/undergroundrap/hatchling/issues/967)
**Trust boundary:** yes <!-- the readiness the broker reads from the supervisor in the Room -->

## Problem

The broker asks the Room supervisor, the program inside the Room image, for what a Room tool does: start a command, read a page, give a file. A broker newer than its Room image can ask for something the image's supervisor doesn't know. The supervisor can't read the request, and closes. The broker then says only "the Room supervisor closed", and the agent tells its owner "nothing was handed over: the Room supervisor closed". Neither can tell what's wrong, or that updating the Room image fixes it.

It happened on a test install whose broker was current and whose Room image predated the request that gives a file (#493): every `give_file` and `give_folder` failed this way, while the older tools kept working.

## Scope

**In scope:**

- The supervisor says, when it's ready, the name of each request it knows. A bare `ready`, as every image so far says, stands for an image from before readiness named them.
- The broker doesn't send a request the image didn't name. Whoever asked hears that the Room image is older than the broker and how to update it, for the owner and for the model, and the session goes on for the image's other tools.
- An image from before readiness named requests that closes when asked something is named as older than the broker, with the same fix, not only "closed".
- The paths that can leave a Room image older than its broker, each closed or covered by the named error.

**Not in scope:**

- A `doctor` check that compares the two before a request is made. That's a later change if it's wanted.
- Updating the Room image on its own. Installing one stays the installer's work.
- Any change to what a request does, or to its answer.

## Acceptance criteria

- [ ] The supervisor says `ready` and the name of each request it knows, its wire tag. The broker reads a bare `ready` as an image from before names, passes over a name it doesn't know, and refuses anything else as invalid readiness, as today.
- [ ] A test fails when a request is added without its name in what readiness says.
- [ ] A request the image didn't name is never sent. Its caller hears an error naming the Room image as older than the broker, what it can't do, and how to update it. The session stays open: a request the image named is still answered.
- [ ] An image from before names that closes when asked something is reported as older than the broker, with the same fix, to the owner and to the model.
- [ ] The paths that can leave a Room image older than its broker are listed in this work order's evidence, each closed or covered by the named error.

## Gates

All must pass before the WO closes:

- [ ] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [ ] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [ ] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`. Every surviving mutant is killed by a new test, or proven equivalent in writing in `.cargo/mutants.toml`.
- [ ] Docs that describe the changed behavior are updated in the same change.

## Evidence

Filled in at close.

## Notes

- Names, not a version number. Every request today predates this change, so a version would refuse nothing yet, and its refusal couldn't be tested. Names are tested now, and #967 proposed either.
- Every release that shipped a Room image (v0.9.0 onward) knows every request there is today; the image in #967 was built between releases. So a bare `ready` loses nothing a release had.
- Readiness comes from the supervisor, inside the Room, so it's read strictly: at most 256 bytes, `ready` and then names after single spaces. It only narrows what the broker asks. A supervisor that claims a request it can't serve fails on it, as an unnamed one would.
- A broker older than this change takes at most 5 bytes of readiness, so it ends every session with "oversized Room supervisor frame" under a newer image. The installer makes that pairing only when asked to install an older build of your own over a newer install: see the paths below.
- A close is said to be of an older image only for a request some image from before names didn't know: a page, a search, a change, a file or a folder handed over. Every image knew how to run, stop and hand back a command, so a close on one of those is a crash, and is said as one.
- The bare `ready` and the readiness frames that follow it in one read are taken together: a longer readiness frame can arrive with the next frame.

### The paths that can leave a Room image older than its broker

`scripts/install.sh` always installs the broker it's given, unless it's older than the one installed. It installs a Room image only from a release folder whose `SHA256SUMS` lists one, on x86_64:

| Path | Image | Covered by |
| --- | --- | --- |
| A release, on x86_64 | from the same release | matched |
| The Windows bundle (`--windows-room-bundle`) | the bundled image | matched |
| A release of an older version (`--allow-older`) | from that release | matched |
| A build of your own, with no `SHA256SUMS` | kept as installed | the named error |
| A folder whose `SHA256SUMS` lists no image | kept as installed | the named error |
| aarch64 | none is installed | no Room image to mismatch |
| An older build of your own over a newer install (`--allow-older`, no `SHA256SUMS`) | newer, kept as installed | not covered: every Room tool fails with "oversized Room supervisor frame"; install the release that matches |

