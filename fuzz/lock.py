#!/usr/bin/env python3
"""Write fuzz/Cargo.lock: what Hatchling ships, and what fuzzing adds.

    python3 fuzz/lock.py

The targets fuzz the versions in the workspace's Cargo.lock. What only
fuzzing needs is pinned in added.lock, with its checksums (#1181). This puts
the two together, lets Cargo resolve with them, and fails if it took
anything neither one names. fuzz/Cargo.lock itself isn't kept: every change
to the workspace's would have to be made to it too.

To change what fuzzing adds, edit Cargo.toml, delete from added.lock what it
replaces, and run this: it prints each entry to review and add.
"""

from pathlib import Path
import subprocess
import sys
import tomllib

FUZZ = Path(__file__).resolve().parent
ENTRY = "[[package]]\n"


def entries(lock):
    """The packages of a lockfile: (name, version, checksum), and its text."""
    found = {}
    for text in lock.replace("\r\n", "\n").split(ENTRY)[1:]:
        text = ENTRY + text.split("\n[", 1)[0].rstrip() + "\n"
        package, = tomllib.loads(text)["package"]
        found[package["name"], package["version"], package.get("checksum")] = text
    return found


def together(shipped, added):
    """The shipped lockfile, with each added package it doesn't hold."""
    held = entries(shipped)
    more = [text for key, text in entries(added).items() if key not in held]
    return "\n".join([shipped.rstrip() + "\n", *more])


def unpinned(resolved, shipped, added):
    """The entries of `resolved` that came from neither lockfile. A package
    with no checksum is one of this repository's own."""
    pinned = entries(shipped).keys() | entries(added).keys()
    return [text for key, text in entries(resolved).items()
            if key not in pinned and key[2] is not None]


def main():
    shipped = (FUZZ.parent / "Cargo.lock").read_text(encoding="utf-8")
    added = (FUZZ / "added.lock").read_text(encoding="utf-8")
    lock = FUZZ / "Cargo.lock"
    lock.write_text(together(shipped, added), encoding="utf-8", newline="\n")
    resolved = subprocess.run(["cargo", "metadata", "--format-version", "1"],
                              cwd=FUZZ, check=False, stdout=subprocess.DEVNULL)
    if resolved.returncode != 0:
        sys.exit("cargo could not resolve the fuzz workspace with fuzz/added.lock: see above")
    new = unpinned(lock.read_text(encoding="utf-8"), shipped, added)
    if new:
        lock.unlink()
        print("fuzzing would build these, which nothing pins. Review each, then add it to "
              "fuzz/added.lock:\n", file=sys.stderr)
        sys.exit("\n".join(new))


if __name__ == "__main__":
    main()
