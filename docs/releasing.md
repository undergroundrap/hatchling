# Releasing

How a Hatchling version is cut and published, and how a new crate gets onto crates.io. Most of it is for the maintainer; contributors only need [the rule for new crates](#adding-a-crate).

## How versions work

- **One version for every crate** (lockstep): the root `Cargo.toml`'s `[workspace.package] version`, which every crate inherits, and the matching `[workspace.dependencies]` entries. A release bumps them together, and publishes every crate, changed or not, so every `hatchling-*` crate at one version is known to work together.
- **Before 1.0, a breaking change bumps the minor version** (0.2.0 → 0.3.0); anything else, the patch. The `semver checks` CI job compares each crate's public API with crates.io and says when a change needs the minor bump. A crate not yet on crates.io has nothing to compare with, and is checked from its first release on.
- **`CHANGELOG.md`** is the release notes. Each pull request writes its entry as a file in [`changelog.d/`](../changelog.d/README.md); a release gathers them into the Unreleased section, which becomes the version's section.
- **Milestones** on GitHub plan each version; [Order of work](workorders/README.md#order-of-work) sets their order.

## Cutting a release

1. **A release pull request:**
   - bump the version in the root `Cargo.toml`: `[workspace.package] version` and every `[workspace.dependencies]` entry (all the same string), then `cargo update --workspace` so `Cargo.lock` follows;
   - gather the entries: `python3 scripts/changelog-gather.py` moves every file in `changelog.d/` into Unreleased and deletes it (`release-notes.sh` refuses the release while one is left);
   - rename `## [Unreleased]` in `CHANGELOG.md` to `## [X.Y.Z] - YYYY-MM-DD`, add an empty Unreleased above it, and update the compare links at the bottom. Open a long section with `### In short`, using full links: it's then the GitHub release's notes, which can't be over 125,000 characters;
   - name the new version in [Install](install.md#install)'s clone and download commands, and the supported release in `SECURITY.md` (`git grep -n 'vA.B.C'` for the old version finds them), so the guide on `main` installs the release this pull request makes;
   - all required checks green, including "crates.io dry run", and the `release` workflow's dry run (it runs on a pull request that changes `Cargo.toml` or `Cargo.lock`; when the version was raised earlier, start it by hand on the branch: `gh workflow run release.yml --ref <branch>`): both builds of each target the same, the SBOMs made, and the notes taken from the version's section;
   - a security sweep of everything since the last release, every release: reviewers who didn't write the code read it for ways past each boundary, before the release pull request opens. What they confirm is fixed first, or kept private with the reason it can wait. What was looked at goes in the pull request's description, and no gap still open does;
   - the [release security checklist](release-security-checklist.md) run, each item's result recorded in the pull request's description.
   - the release build installed as an owner installs it, on a machine that never had Hatchling, with nothing changed from its defaults, and what the notes promise tried there: at least a chat, a command in the agent's computer, a file each way, something about yourself told in a new conversation, kept without asking and known after a restart, and the same with one of its skills enabled, while what that skill's description says waits for your yes (WO-069). Tests set up the broker themselves, so only an install shows its defaults working together (#1078). CI tries these on every change, with a script for a model ([`bench/hatchling_bench/promises.py`](../bench/hatchling_bench/promises.py)): **a promise the notes add is added there too**. This step is a person's own look, which a script doesn't replace;
   - [the scorecard](scorecard.md) updated: every row this release changes done again on a fresh install, with ✅ only for what a person did;
   - the [soak](soak.md) green: its workflow runs on this pull request, as it changes `CHANGELOG.md`, and compares with the last release's record. Download its `soak` artifact and add it to the pull request as `docs/evidence/soak/vX.Y.Z.json`, so the next release compares with this one. Say in the pull request's description each measure that changed much from the last release, and why.
2. **Merge it**, and wait for `main`'s CI to pass.
3. **Tag the merge commit and push the tag.** That's the release. Only an admin can create, move or delete a `v*` tag (the "Protect release tags" rule set), and only a `v*` tag's run may use the `release` environment, the one crates.io trusts:

   ```bash
   git fetch origin && git tag -a vX.Y.Z origin/main -m "Hatchling X.Y.Z"
   ```

   ```bash
   git push origin vX.Y.Z
   ```

4. **CI releases it.** The `release` workflow (`.github/workflows/release.yml`) starts on the tag:
   - **It refuses a bad tag:** one that isn't `vX.Y.Z`, whose commit isn't on `main`, that disagrees with the workspace version, whose version has no dated, non-empty section in `CHANGELOG.md`, or while `changelog.d/` still holds an entry not gathered ([`scripts/release-notes.sh`](../scripts/release-notes.sh) takes the section).
   - **It builds:**
     - the released programs (`hatchling-broker`, `hatchling-agent`, `hatchling-host`, `hatchling-browser`, `hatchling-speech` and `hatchling`) for `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu`, with [`scripts/release-build.sh`](../scripts/release-build.sh): the pinned toolchain, `--locked` and `cargo auditable`, inside a build root made from a pinned Debian 12 snapshot, so the linker, the C library and the C startup objects are the snapshot's, not the build machine's. A program linked by another linker, or that needs a glibc newer than 2.34, is refused;
     - each target twice, on two different Ubuntu releases (24.04 and 26.04), from different checkout paths and `CARGO_HOME`s; the release goes out only if the two builds are byte-identical.
   - **It builds the app** (`scripts/release-artifacts.sh ui`) twice, from different paths, into `hatchling-ui.tar.gz`, and refuses to release unless the two are byte-identical.
   - **It builds the Windows setup** from the first x86_64 build and the app, and scans it with Microsoft Defender: a build it flags goes no further.
   - **It builds the x86_64 room system image** twice on separate runners, compares the outputs byte for byte, and exercises a read-only dm-verity mount.
   - **It describes them:** a CycloneDX SBOM per program and target, `SHA256SUMS` of every file, and a build-provenance attestation of each file, SBOMs and `SHA256SUMS` included.
   - **It publishes:**
     - the GitHub release, with those files and the version's changelog section as its notes ([`scripts/publish-github-release.sh`](../scripts/publish-github-release.sh) tries again when GitHub itself fails, and first looks at what the failed try left);
     - every crate on crates.io: each is packaged and built from its package in a job with no token, then a short-lived token through trusted publishing, and [`scripts/publish-crates.sh --existing-only --no-verify`](../scripts/publish-crates.sh), which publishes each crate in dependency order without building it, and skips any already there at this version.

   No crates.io token is stored anywhere, and no job that builds, or runs a dependency's build script or macro, holds a token that can write, sign or publish. Watch the run under Actions.
5. **Check** that the release has its 36 files, including the five room image assets and `SHA256SUMS`. Verify one binary as [below](#verifying-a-release), and the [room image](#room-system-image) and its root hash the same way:

   ```bash
   for f in room-system-x86_64.squashfs room-system-x86_64.root-hash; do gh attestation verify "$f" --repo undergroundrap/hatchling --signer-workflow undergroundrap/hatchling/.github/workflows/release.yml --source-ref refs/tags/vX.Y.Z || break; done
   ```

   The root hash is what the Room's dm-verity mount trusts, so a release whose image or root hash fails this is pulled, not shipped. Then check that each crate shows the new version on crates.io and builds on docs.rs. A warning on the crates.io job means a crate new to crates.io was skipped. See [Adding a crate](#adding-a-crate).

If the workflow fails before the GitHub release, nothing was published: fix the cause on `main`, delete the tag (`git push origin :vX.Y.Z`, then `git tag -d vX.Y.Z`) and tag the fixed commit. If it fails in the crates.io job, the crates it already published stay published (crates.io never deletes a version): fix the cause, then re-run the job; the script skips what's already there and publishes the rest. A bad version can be **yanked** on crates.io (`cargo yank --version X.Y.Z <crate>`), which stops new projects from picking it up without breaking existing lockfiles; then release a fixed version.

## Verifying a release

Each release from 0.5.0 on has, for each target (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`):
- the programs, each `<program>-<target>`;
- an SBOM of each, `<program>-<target>.cdx.json`: the crates it's built from and, from 0.13.0, the Debian packages it was built with;
- `build-info-<target>.txt`, the toolchain and build root that built them (before 0.13.0, the runner image), and the oldest glibc each runs on (2.34: Debian 12, Ubuntu 22.04, RHEL 9 and later);
- `hatchling-ui.tar.gz`, the app `hatchling-host` serves, built twice like the programs: extract it and point `HATCHLING_HOST_UI` at its `ui` directory;
- from 0.8.0, `hatchling-installer.tar.gz` (`scripts/install.sh` and `packaging/`, the same bytes from the same commit) and `get-hatchling.sh` (`scripts/get.sh`, naming its own tag), which install it with no clone: [Quick install](install.md#quick-install). `scripts/release-installer.sh` makes both;
- and `SHA256SUMS`, of all of them.

**That it's the file the release published:**

```bash
sha256sum --check --ignore-missing SHA256SUMS
```

**That this repository's release workflow built it, from the tag:** with the [GitHub CLI](https://cli.github.com/), for each file:

```bash
gh attestation verify hatchling-broker-x86_64-unknown-linux-gnu --repo undergroundrap/hatchling --signer-workflow undergroundrap/hatchling/.github/workflows/release.yml --source-ref refs/tags/vX.Y.Z
```

It checks the file's SHA-256 against an attestation signed for this repository's workflow, on GitHub's runners, at that tag. A file that any of those differs for fails, including one built anywhere else, unless it's byte-identical to the release's (see the next section). Verifying works on the file under any name, so it can check an installed program too (`/usr/local/bin/hatchling-broker`).

`scripts/install.sh` does this itself when `gh` is installed and signed in as the user who runs it with `sudo`: it verifies `SHA256SUMS` (the workflow attests it with the rest), and every file it installs has just matched `SHA256SUMS`. It doesn't pin the tag, but it stops before installing a release older than the one installed (an old release can carry a fixed vulnerability), unless `--allow-older` asks for it. Without `gh`, signed out or offline, it can't check, and stops, unless `--unverified` asks it to go on; a release `gh` checks and finds isn't this project's is refused either way. It can't check the first `curl` + `sh` install by itself, since whoever could replace a release could replace `get-hatchling.sh` too: verify `get-hatchling.sh` first, as [the install guide](install.md#quick-install) says.

**What's in it:** the SBOM lists every crate the program is built from, with its version and license. The same list is embedded in the binary itself; [`cargo audit`](https://crates.io/crates/cargo-audit) checks it against the RustSec advisories:

```bash
cargo audit bin hatchling-broker-x86_64-unknown-linux-gnu
```

### Room system image

From 0.9, the x86_64 room image is released as `room-system-x86_64.squashfs` with its `.verity` hash tree, `.root-hash`, `.contents.txt` package inventory, and CycloneDX `.sbom.json`. The image uses SquashFS gzip compression for WSL compatibility. `SHA256SUMS` and the release attestations cover all five. Verify the image and its root hash against the release's attestation before using that root to authenticate data. The root hash is the trust anchor for dm-verity. The format uses SHA-256, 4096-byte data and hash blocks, verity format 1 without a superblock, and the image SHA-256 as salt.

Every release run, the dry run included, then scans the verified image for known vulnerabilities and stops on a critical one with a fix out ([dependency review](dependency-review.md#the-rooms-image)). Its findings are the run's `room-image-vulnerabilities` artifact.

The Windows Setup job embeds all five from the verified Room build and records their digests in its embedded manifest. The release workflow attests the resulting Setup executable. The owner [verifies the executable before running it](windows.md#verify-setup-before-running-it). WSL checks the staged files and writes the admission record after publishing the verified image and hash tree.

The builder uses signed Debian 13 archives from a dated snapshot, the hash-pinned upstream Node LTS binary, and the hash-pinned Python wheels in `scripts/room-image-wheels.lock`. It checks the exact signed indexes used by APT before running package scripts. APT checks the package digests through those indexes. Debian supplies the remaining libraries and retains their package and copyright records. The package inventory records both Debian's Pillow package and the newer wheel used by the Python interpreter for `pdfplumber`. Refresh the snapshot and upstream hashes with release updates. The build requires x86_64 Ubuntu 26.04 with `mmdebstrap`, `debian-archive-keyring`, `squashfs-tools`, and `cryptsetup-bin`. CI logs their versions.

Two independent CI jobs, on two different Ubuntu releases (26.04 and 24.04), compile the unpublished room supervisor as a static x86-64 GNU binary from the locked workspace, with `scripts/room-supervisor-build.sh`. It builds inside a build root made from the image's own Debian snapshot (`room-image.sh build-root`): gcc, glibc's `libc.a`, libgcc and binutils come from that snapshot, their package versions and the SHA-256 of every C file a static link takes are pinned in `room-image.sh`, and a build root that differs is refused. The build runs as an unprivileged user, with no network, in its own mount and PID namespaces, the source and the pinned Rust toolchain read-only. The link line is kept, and every file it names must come from the build root or the Rust toolchain. So nothing of the machine that builds it reaches the binary, and a release's supervisor can be rebuilt byte for byte later from the same commit and snapshot. Each job then runs the supervisor's proofs under its filter against the binary it ships. A fresh image job for each build receives only the ELF and copies it as data. The image contains it at the fixed root-owned path `/usr/local/libexec/hatchling-room`. The contents inventory and SBOM both record its SHA-256, and what it was built with, from `room-image.sh`'s pins, not from the build job; the SBOM nests those packages in the supervisor's component. The image's verity root covers the executable. A snapshot refresh changes the supervisor's bytes along with the image's. The Rust toolchain (rustc and its standard library) comes from rustup, pinned by version and checked by its hashes.

To replay the image jobs in a disposable x86_64 Linux environment with `mmdebstrap` and `debian-archive-keyring`, give a dedicated unprivileged `room-builder` user the pinned Rust toolchain and an empty `CARGO_HOME` of its own. Use two independent trusted checkouts of the same commit. The build script runs as root to make the build root and its mounts; Cargo runs only as `room-builder`, inside the build root, with no network. `room-builder` must have no sudo access and no write access to those checkouts. Transfer only the two built executables into the image stage. Run the kernel probe in a private mount and network namespace.

```bash
sysroot=$(sudo -H -u room-builder rustc +1.98.1 --print sysroot)
(cd /path/to/build-a && sudo bash scripts/room-supervisor-build.sh /tmp/supervisor-a room-builder "$sysroot" /home/room-builder/cargo-a)
(cd /path/to/build-b && sudo bash scripts/room-supervisor-build.sh /tmp/supervisor-b room-builder "$sysroot" /home/room-builder/cargo-b)
staging=$(mktemp -d)
cp -P -- /tmp/supervisor-a/hatchling-room "$staging/room-a"
cp -P -- /tmp/supervisor-b/hatchling-room "$staging/room-b"
(cd /path/to/trusted-image-a && sudo bash scripts/room-image.sh build /tmp/room-a "$staging/room-a")
(cd /path/to/trusted-image-b && sudo bash scripts/room-image.sh build /tmp/room-b "$staging/room-b")
(cd /path/to/trusted-image-a &&
    bash scripts/room-image.sh compare /tmp/room-a /tmp/room-b &&
    sudo unshare --mount --net --propagation private bash scripts/room-image-probe.sh /tmp/room-a)
```

The probe mounts the image read-only with `nodev` and `nosuid`, runs tools and Python libraries from it, and verifies refusal of tampered and missing images. It checks the installed supervisor's ownership, permissions and digest, then exercises the startup handshake as an unprivileged user in a fresh PID namespace. The installer and room launcher will consume these artifacts in their integration slices. In the room, libraries that use `sendmsg` terminate with `SIGSYS` under its syscall filter. The filter refuses `setsockopt`.

## Reproducing a build

From 0.13.0, the release's programs can be rebuilt byte for byte on any Linux machine of the target's architecture, now or later: everything that reaches their bytes is pinned, by hash or by version. The linker, C library and C startup objects come from a Debian 12 snapshot whose signed indexes are pinned by SHA-256 in [`scripts/release-build.sh`](../scripts/release-build.sh), Rust by version from `rust-toolchain.toml`, and the crates by hash from `Cargo.lock`. You need root, to make the build root, plus `mmdebstrap`, `debian-archive-keyring`, rustup and a C compiler (for the next step alone).

From a clone of the tag:

```bash
git clone --branch vX.Y.Z https://github.com/undergroundrap/hatchling hatchling-vX.Y.Z
```

`cargo-auditable` writes each program's list of crates into it, so the version matters: 0.7.7. It has to be static, to run in the build root (on an Arm machine, write `aarch64` for `x86_64`, here and below):

```bash
cd hatchling-vX.Y.Z && rustup target add x86_64-unknown-linux-musl && cargo install cargo-auditable --version 0.7.7 --locked --target x86_64-unknown-linux-musl --root ../auditable
```

```bash
mkdir ../cargo-home && sudo bash scripts/release-build.sh ../out "$USER" "$(rustc --print sysroot)" ../cargo-home ../auditable/bin/cargo-auditable
```

It builds only from a clone with no changes to its tracked files, and the programs it builds say so: `hatchling-broker --version` names the tag's commit and a release build. It builds in `/tmp`: if that's small, name another folder with `sudo TMPDIR=<folder> bash …`. Cargo runs as you, never as root, and with no network once the crates are fetched. Then compare `../out/`'s programs with `SHA256SUMS`. If a program differs, compare `../out/build-info-<target>.txt` with the release's first. The release workflow does this for every release, twice per target, on two Ubuntu releases.

Releases before 0.13.0 took the linker and C startup objects from the build machine. To rebuild one, use the runner image its `build-info-<target>.txt` names, and `scripts/release-artifacts.sh build out` from its tag.

## Trusted publishing setup

Each published crate trusts the release workflow, once, on crates.io:

| Field | Value |
| --- | --- |
| Repository owner | `undergroundrap` |
| Repository name | `hatchling` |
| Workflow filename | `release.yml` |
| Environment | `release` |

[`scripts/setup-trusted-publishing.sh`](../scripts/setup-trusted-publishing.sh) sets it for every crate through crates.io's API, in any order (the settings don't depend on each other):

1. On crates.io, make a token: Account Settings → API Tokens → New Token, expiring in a day, with **only** the `trusted-publishing` scope.
2. From the repository root, on Linux or WSL:

   ```bash
   bash scripts/setup-trusted-publishing.sh
   ```

   It asks for the token without echoing it, skips crates that already trust the workflow, and is safe to re-run.
3. Revoke the token.

By hand instead: the crate's page → **Settings → Trusted Publishing → Add**, with the values above. A crate without it is skipped by the release workflow, with a warning.

## Adding a crate

Most new code is a module in an existing crate, behind a feature if it's optional. A new crate is for code that brings heavy dependencies most users don't need (a cloud or secret-manager client, say) or that ships its own program. [CONTRIBUTING](../CONTRIBUTING.md#adding-a-crate) has the checklist for the pull request.

A development or test crate sets `publish = false` and stops there. A published one ships in the next release, and needs the maintainer once:

1. **The release goes out as usual.** The release workflow publishes everything it can, skips the new crate (and any crate that depends on it), and names them in a warning. crates.io only lets the account owner create a crate, and trusted publishing can't create one.
2. **The first publish, by hand.** On crates.io, make a token: Account Settings → API Tokens → New Token, expiring in a day, scopes `publish-new` and `publish-update`. Then, on a Linux machine or WSL, from a fresh clone of the release tag:

   ```bash
   git clone --branch vX.Y.Z https://github.com/undergroundrap/hatchling hatchling-vX.Y.Z
   ```

   ```bash
   cd hatchling-vX.Y.Z
   ```

   ```bash
   cargo login
   ```

   `cargo login` shows the token on the screen as you paste it, so paste it where nothing records the screen (no screen sharing, recording or screenshot). Run all of this as the user whose Rust toolchain it is, in `bash`; a root shell has neither.

   ```bash
   bash scripts/publish-crates.sh
   ```

   It skips every crate already on crates.io at that version, and publishes the rest in dependency order: the new crate, then whatever was waiting on it. crates.io limits how fast an account can create new crates (on 2026-10-11: a burst of 5, then about one per 10 minutes); the script waits that out and is safe to re-run.
3. **Revoke the token** on crates.io, then run `cargo logout`. Logging out only deletes the local copy; revoking kills it.
4. **Trusted publishing** for the new crate: run `scripts/setup-trusted-publishing.sh` again, as above (it skips the crates already set up). From then on, releases publish it with the rest.

The first publish of all 21 crates (0.1.1, 2026-10-11) went this way, and took about two and a half hours because of that rate limit.

## Signing Hatchling's skills

The skills an install ships ([skills](skills.md)) are in `packaging/skills`, each signed with the maintainer's key, whose public half is in `packaging/skill-trust-roots`. The private key is the maintainer's alone: it never goes in a repository, an argument, the environment or CI, and it's kept in a Linux machine or WSL distro used for nothing but signing, with a backup off the machine.

**After a playbook changes:** raise its `version` in `manifest.json` (any change to any file is a new version, which owners enable again), then sign it in that terminal and check it:

```bash
hatchling skill sign packaging/skills/<name> --key <key-file>
```

```bash
hatchling skill check packaging/skills/<name> --root <public key from packaging/skill-trust-roots>
```

Only `manifest.json` changes. `hatchling-dev audit` fails while any shipped skill doesn't verify under `packaging/skill-trust-roots`, so a playbook edited without being signed again can't be released.

**Restoring the key from its backup:** write it back as a file of its two lines (the header, then the key), readable by you alone (`chmod 600`: the signer refuses any other mode), and check a shipped skill verifies with `hatchling skill check` as above.

**If the key is lost or leaked:** make a new one with `hatchling skill key new` and sign every shipped skill again. An update keeps an owner's `/etc/hatchling/skill-trust-roots` as it is, so existing installs don't trust a new key until their owner adds it: a release that changes the key says so in its notes. A leaked key is a security incident ([SECURITY.md](../SECURITY.md)): owners take it out of that file, which drops every skill it signed.
