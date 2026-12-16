#!/usr/bin/env python3
"""Start the supervisor from a mounted Room image, as the probe's last look.

    sudo python3 -I scripts/room-image-startup.py MOUNTED_IMAGE IMAGE_DIRECTORY

It checks the program against the image's two inventories, starts it as an
unprivileged user, and waits for it to say it's ready and then to exit.
room-image-probe.sh runs it; test_room_image_startup.py calls `readiness`
with what this build's supervisor says (#1211).
"""

import hashlib
import json
from pathlib import Path
import socket
import stat
import subprocess
import sys
import tempfile
import time

PROGRAM = "/usr/local/libexec/hatchling-room"
# As long as an installed spawner waits for a Room. A start takes
# milliseconds, and the time is printed; this only outlasts a stalled
# runner (#1002).
READY = 30
# The most bytes readiness takes: hatchling_core::room::READINESS_BYTES.
READINESS_BYTES = 256


def readiness(frames):
    """Read a supervisor's first frame: what was read, and the requests it
    names, or None for those when it isn't ready with what it knows.

    Readiness is "ready" and the name of each request the supervisor knows,
    after single spaces (WO-071), framed by its length in four bytes.
    """
    head = frames.read(4)
    size = int.from_bytes(head, "big") if len(head) == 4 else 0
    said = frames.read(size) if 0 < size <= READINESS_BYTES else b""
    ready, *names = said.split(b" ")
    if len(said) != size or ready != b"ready" or not names or b"" in names:
        return head + said, None
    return head + said, names


def installed(root, artifacts):
    """Check the program's owner and mode, and that both inventories hold
    its digest, which is returned."""
    binary = root / PROGRAM.lstrip("/")
    info = binary.lstat()
    assert stat.S_ISREG(info.st_mode) and info.st_uid == info.st_gid == 0
    assert stat.S_IMODE(info.st_mode) == 0o755
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    inventory = (artifacts / "room-system-x86_64.contents.txt").read_text().splitlines()
    rows = [row.split("\t") for row in inventory if row.startswith("hatchling-room\t")]
    assert len(rows) == 1 and rows[0][4:] == [digest]
    sbom = json.loads((artifacts / "room-system-x86_64.sbom.json").read_text())
    entries = [entry for entry in sbom["components"] if entry["name"] == "hatchling-room"]
    assert len(entries) == 1 and entries[0]["type"] == "application"
    assert entries[0]["hashes"] == [{"alg": "SHA-256", "content": digest}]
    return digest


def start(root):
    """Start the supervisor, and return how long it took to be ready.

    The PID namespace's trusted init retains its death signal and exits with
    chroot, so a candidate's descendants cannot hold the mount open.
    """
    peer, endpoint = socket.socketpair()
    # The supervisor's stderr is kept, and printed with its exit status if it
    # fails to say it's ready or to exit cleanly (#1002).
    with peer, endpoint, tempfile.TemporaryFile() as log:
        fd = endpoint.fileno()
        started = time.monotonic()
        process = subprocess.Popen(
            ["unshare", "--pid", "--fork", "--kill-child", "bash", "-c",
             'fd=$1; shift; exec 3<&"$fd"; if [[ $fd != 3 ]]; then exec {fd}<&-; fi; '
             'setpriv --no-new-privs chroot --userspec=65534:65534 --groups="" "$@"; status=$?; exit "$status"',
             "room-image-probe", str(fd), str(root), PROGRAM],
            env={"PATH": "/usr/sbin:/usr/bin:/sbin:/bin", "LC_ALL": "C"},
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=log,
            pass_fds=(fd,),
        )

        def failed(why):
            if process.poll() is None:
                process.kill()
            status = process.wait()
            log.seek(0)
            text = log.read().decode(errors="replace").rstrip()
            print(f"Supervisor failed after {time.monotonic() - started:.3f} s: {why}; "
                  f"exit status {status}", file=sys.stderr)
            print("Supervisor stderr:" + (f"\n{text}" if text else " (empty)"), file=sys.stderr)
            sys.exit(1)

        try:
            endpoint.close()
            peer.settimeout(READY)
            try:
                with peer.makefile("rb") as frames:
                    said, names = readiness(frames)
            except TimeoutError:
                failed(f"no ready frame within {READY} s")
            ready = time.monotonic() - started
            if names is None:
                failed(f"its first frame was {said!r}, not ready with what it knows")
            peer.close()
            try:
                status = process.wait(timeout=4)
            except subprocess.TimeoutExpired:
                failed("it did not exit within 4 s of its socket closing")
            if status != 0:
                failed("it exited unsuccessfully")
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
    return ready


def main():
    if len(sys.argv) != 3:
        sys.exit("usage: room-image-startup.py MOUNTED_IMAGE IMAGE_DIRECTORY (as root)")
    root, artifacts = map(Path, sys.argv[1:])
    digest = installed(root, artifacts)
    ready = start(root)
    print(f"Supervisor ready in {ready * 1000:.1f} ms and both inventories match SHA-256 {digest}")


if __name__ == "__main__":
    main()
