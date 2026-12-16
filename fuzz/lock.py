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
    """The packages of a lockfile: (name, version, source, checksum), and
    each one's text."""
    found = {}
    for text in lock.replace("\r\n", "\n").split(ENTRY)[1:]:
        text = ENTRY + text.split("\n[", 1)[0].rstrip() + "\n"
        package, = tomllib.loads(text)["package"]
        found[package["name"], package["version"],
              package.get("source"), package.get("checksum")] = text
    return found


def together(shipped, added):
    """The shipped lockfile and the added packages, as one."""
    return "\n".join([shipped.rstrip() + "\n", *entries(added).values()])


def wrong(resolved, shipped, added):
    """What's wrong with `resolved`, or None: it holds what neither lockfile
    names, or the added one names what it shouldn't any more."""
    resolved, shipped, added = map(entries, (resolved, shipped, added))
    # Only a package with no source is one of this repository's own: one
    # from git has a source, and no checksum.
    new = [text for key, text in resolved.items()
           if key[2] is not None and key not in shipped and key not in added]
    if new:
        return ("fuzzing would build these, which nothing pins. Review each, then add it to "
                "fuzz/added.lock:\n\n" + "\n".join(new))
    # Kept there, it could be taken in place of the version that ships.
    names = {key[0] for key in shipped}
    stale = [f"{key[0]} {key[1]}" for key in added if key[0] in names or key not in resolved]
    if stale:
        return ("Hatchling ships these now, or fuzzing no longer needs them. Take each out of "
                "fuzz/added.lock: " + ", ".join(stale))
    return None


def resolve(*args):
    """Let Cargo resolve the fuzz workspace; it says why if it can't."""
    command = ["cargo", "metadata", "--format-version", "1", *args]
    if subprocess.run(command, cwd=FUZZ, check=False, stdout=subprocess.DEVNULL).returncode != 0:
        return "cargo could not resolve the fuzz workspace with fuzz/added.lock: see above"
    return None


def main():
    shipped = (FUZZ.parent / "Cargo.lock").read_text(encoding="utf-8")
    added = (FUZZ / "added.lock").read_text(encoding="utf-8")
    lock = FUZZ / "Cargo.lock"
    lock.write_text(together(shipped, added), encoding="utf-8", newline="\n")
    # Again with the lockfile held as it is, as cargo-fuzz can't be told to:
    # what's built is what was checked.
    why = (resolve() or wrong(lock.read_text(encoding="utf-8"), shipped, added)
           or resolve("--locked"))
    if why:
        lock.unlink()
        sys.exit(why)


if __name__ == "__main__":
    main()
