# WO-071: The Room image names the requests it knows, and one older than the broker is named

**Status:** CLOSED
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

- [x] The supervisor says `ready` and the name of each request it knows, its wire tag. The broker reads a bare `ready` as an image from before names, passes over a name it doesn't know, and refuses anything else as invalid readiness, as today. *`readiness_is_read_strictly` and `readiness_names_every_request_by_its_tag` (core); `readiness_of_all_its_bytes_is_taken` and `readiness_past_its_bound_or_empty_is_refused_from_its_head_alone` (broker).*
- [x] A test fails when a request is added without its name in what readiness says. *`readiness_names_every_request_by_its_tag`: each request in `each_ask` goes by its wire tag, and readiness names them all, in order. `Ask::name` is an exhaustive match, so a new request can't go without a name; that it's added to `each_ask`, the list of requests the tests cover, is by hand.*
- [x] A request the image didn't name is never sent. Its caller hears an error naming the Room image as older than the broker, what it can't do, and how to update it. The session stays open: a request the image named is still answered. *`a_request_the_supervisor_did_not_name_is_refused_by_name_and_the_rest_go_on`, `a_job_the_supervisor_did_not_name_a_part_of_is_refused_by_name`, `an_older_image_is_named_with_how_to_update_it`.*
- [x] An image from before names that closes when asked something is reported as older than the broker, with the same fix, to the owner and to the model. *`a_supervisor_that_named_nothing_and_closed_on_a_request_is_said_to_be_older`, `only_a_close_an_older_image_explains_is_said_to_be_one`.*
- [x] The paths that can leave a Room image older than its broker are listed in this work order's evidence, each closed or covered by the named error. *The table under Notes. The one path not covered, an older build of your own over a newer install, is named there with its fix.*

## Gates

All must pass before the WO closes:

- [x] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [x] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [x] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`. Every surviving mutant is killed by a new test, or proven equivalent in writing in `.cargo/mutants.toml`.
- [x] Docs that describe the changed behavior are updated in the same change.

## Evidence

Landed in #1210 (squash 1c002106). `main`'s tree after the merge equals the gated head's, c989d775.

- **Gates.** The quick check on c989d775: clippy 1.98.1 and 1.85.0 exit 0, every test passed; CI's `gate (1.98.1)` and `gate (1.85.0)` passed. The full chain's gate ran with real cells required (`HATCHLING_REQUIRE_CELL=1`): GL-GREEN. `docs/arch/trust-boundary.md` and `changelog.d/fixed-967-room-image-older.md` changed with it.
- **Hand-breaks:** 19 of 19 caught. They break, in turn: a request's name, readiness leaving one out, an empty name, unknown-only names, an unnamed image, the refusal itself, a refused page, a refused stop, each part of the relabel guard (named image, failed read, a command), the agent's words, frames that come with readiness, readiness read at five bytes, admission taking readiness past its bound or any frame as readiness, admission reading the body before its size is checked, and an empty readiness taken as bare `ready`.
- **Mutants:** core 12 tested (11 caught, 1 unviable), broker 29 tested (26 caught, 3 unviable), 0 missed. A first chain, before review, missed two: `too_old` and `closed_on` returning other text, as the tests built their expected sentences with those same functions. `an_older_image_is_named_with_how_to_update_it` now pins both sentences word for word.
- **What CI found.** Two jobs the local gate doesn't run, "cells as root" and "reproducible room image and kernel proof", each had their own copy of the old check for exactly `\0\0\0\x05ready`: the mount helper's admission check (`room_launch.rs`) and `scripts/room-image-probe.sh`. Both now read one framed readiness of at most 256 bytes; admission judges it with `Known::read`, as the session does. Follow-ups so this can't recur unseen: #1211 (one source for the probe's names, tested locally) and #1212 (`check.sh` can run the image proof).
- **Review.** A fresh-context review found nothing at the trust boundary: parsing is exact and bounded, and the supervisor's bytes never reach a message. Medium: any close by a bare-`ready` image with a request outstanding was called "older image", even a crash running a command; now only requests an early image could lack are relabelled. Low, fixed: the older-broker pairing and the `--allow-older` own-build path, now in the table under Notes; the changelog's claim for images already installed. A second review, of the admission and probe fix, found no high or medium defects; its low finding (no test pinned that admission refuses a length from the 4-byte head before reading its body) is fixed by `readiness_past_its_bound_or_empty_is_refused_from_its_head_alone`, and its other (the probe accepts any names after `ready`) moved to #1211.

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

