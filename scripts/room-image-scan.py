"""Judge a vulnerability scan of the Room's image (#958).

    python3 -I room-image-scan.py <grype.json> <grype.cdx.json> <room-system-x86_64.sbom.json>

Grype scans the unpacked image itself: its dpkg database, the wheels'
metadata and Node's binary. This reads what it wrote and prints a
Markdown report: every finding counted by severity and fix, and the
critical and high ones listed. It exits 1 if

  - the scan didn't take the image for Debian 13, so Debian's own
    advisories were never read;
  - a Debian package, wheel or Node that the image's SBOM lists wasn't
    found by the scan, at the same version, so it was never checked;
  - a critical vulnerability has a fix out: the image should be rebuilt
    from a newer snapshot, or the pin moved, before a release.

Everything else is listed for the release's security checklist (item 8).
"""
import json
import re
import sys
from collections import Counter
from pathlib import Path

DEBIAN = "13"
SEVERITIES = ["Critical", "High", "Medium", "Low", "Negligible", "Unknown"]
LISTED = {"Critical", "High"}


def key(kind, name, version):
    if kind == "pypi":
        name = re.sub(r"[-_.]+", "-", name).lower()
    return kind, name, version


def ours(sbom):
    """What the image's SBOM says it holds that a scan can check."""
    for component in sbom["components"]:
        purl = component.get("purl", "")
        if purl.startswith("pkg:deb/"):
            yield key("deb", component["name"], component["version"])
        elif purl.startswith("pkg:pypi/"):
            yield key("pypi", component["name"], component["version"])
        elif component["name"] == "nodejs":
            yield key("binary", "node", component["version"])


def scanned(catalog):
    """What the scan found in the image."""
    found = set()
    for component in catalog.get("components", []):
        purl = component.get("purl", "")
        name, version = component.get("name"), component.get("version")
        if purl.startswith("pkg:deb/"):
            found.add(key("deb", name, version))
        elif purl.startswith("pkg:pypi/"):
            found.add(key("pypi", name, version))
        elif purl.startswith("pkg:generic/node@"):
            found.add(key("binary", "node", version))
    return found


def judge(scan, catalog, sbom):
    """The report's lines, and whether the image may be released."""
    lines, ok = ["## The Room image's known vulnerabilities", ""], True

    distro = scan.get("distro") or {}
    name, version = distro.get("name"), str(distro.get("version", ""))
    if name != "debian" or version.split(".")[0] != DEBIAN:
        lines += [f"**Refused:** the scan took the image for {name or 'no distribution'} {version},"
                  f" not Debian {DEBIAN}, so Debian's advisories weren't read.", ""]
        ok = False

    missing = sorted(set(ours(sbom)) - scanned(catalog))
    if missing:
        lines += ["**Refused:** the scan didn't find these, at these versions, so it never checked them:", ""]
        lines += [f"- {kind} `{name}` {version}" for kind, name, version in missing]
        lines += [""]
        ok = False

    matches = scan.get("matches", [])
    counts = Counter((m["vulnerability"].get("severity", "Unknown"),
                      m["vulnerability"].get("fix", {}).get("state", "unknown")) for m in matches)
    states = sorted({state for _, state in counts})
    lines += [f"{len(matches)} findings in {len(set(ours(sbom)))} packages the image lists.", ""]
    if matches:
        lines += ["| Severity | " + " | ".join(states) + " |", "|---|" + "---|" * len(states)]
        for severity in SEVERITIES:
            if any(counts[(severity, state)] for state in states):
                lines += [f"| {severity} | " + " | ".join(str(counts[(severity, state)]) for state in states) + " |"]
        lines += [""]

    blocking = 0
    listed = [m for m in matches if m["vulnerability"].get("severity") in LISTED]
    if listed:
        lines += ["| Severity | Package | Version | Vulnerability | Fix |", "|---|---|---|---|---|"]
    for match in sorted(listed, key=lambda m: (m["vulnerability"]["severity"] != "Critical",
                                               m["artifact"]["name"], m["vulnerability"]["id"])):
        vulnerability, artifact = match["vulnerability"], match["artifact"]
        fix = vulnerability.get("fix", {})
        fixed = fix.get("state") == "fixed"
        if fixed and vulnerability["severity"] == "Critical":
            blocking += 1
        fix_text = ", ".join(fix.get("versions", [])) if fixed else fix.get("state", "unknown")
        lines += [f"| {vulnerability['severity']} | {artifact['name']} | {artifact['version']}"
                  f" | {vulnerability['id']} | {fix_text} |"]
    if listed:
        lines += [""]
    if blocking:
        lines += [f"**Refused:** {blocking} critical with a fix out. Rebuild the image from a newer"
                  " Debian snapshot, or move the pin, before releasing.", ""]
        ok = False
    return lines, ok


def main(argv):
    scan, catalog, sbom = (json.loads(Path(path).read_text(encoding="utf-8")) for path in argv[1:4])
    lines, ok = judge(scan, catalog, sbom)
    print("\n".join(lines))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
