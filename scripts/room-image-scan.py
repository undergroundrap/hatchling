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
  - a critical vulnerability in a package the SBOM lists has a fix out:
    the image should be rebuilt from a newer snapshot, or the pin moved,
    before a release.

A finding's severity is the higher of its source's and NVD's. Debian's
tracker never says critical, so going by its rating alone, no Debian
package could ever stop a release. A Python package the SBOM doesn't list
is Debian's own (python3-lxml's files, say), which its Debian package's
advisories decide: Debian backports fixes without changing the upstream
version, so it is listed, never refused.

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
# What the scan calls a kind of package, where the SBOM says it otherwise.
KINDS = {"python": "pypi"}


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


def rating(match):
    """The higher of the finding's own severity and NVD's, and whether
    NVD's is the one taken."""
    own = match["vulnerability"].get("severity", "Unknown")
    nvd = [related.get("severity", "Unknown") for related in match.get("relatedVulnerabilities", [])
           if related.get("namespace", "").startswith("nvd")]
    known = [s for s in [own, *nvd] if s in SEVERITIES[:-1]]
    if not known:
        return "Unknown", False
    best = min(known, key=SEVERITIES.index)
    return best, best != own


def listed_in(match, ours_):
    artifact = match["artifact"]
    return key(KINDS.get(artifact.get("type"), artifact.get("type")), artifact["name"], artifact["version"]) in ours_


def judge(scan, catalog, sbom):
    """The report's lines, and whether the image may be released."""
    lines, ok = ["## The Room image's known vulnerabilities", ""], True

    distro = scan.get("distro") or {}
    name, version = distro.get("name"), str(distro.get("version", ""))
    if name != "debian" or version.split(".")[0] != DEBIAN:
        lines += [f"**Refused:** the scan took the image for {name or 'no distribution'} {version},"
                  f" not Debian {DEBIAN}, so Debian's advisories weren't read.", ""]
        ok = False

    ours_ = set(ours(sbom))
    missing = sorted(ours_ - scanned(catalog))
    if missing:
        lines += ["**Refused:** the scan didn't find these, at these versions, so it never checked them:", ""]
        lines += [f"- {kind} `{name}` {version}" for kind, name, version in missing]
        lines += [""]
        ok = False

    matches = scan.get("matches", [])
    counts = Counter((rating(m)[0], m["vulnerability"].get("fix", {}).get("state", "unknown")) for m in matches)
    states = sorted({state for _, state in counts})
    lines += [f"{len(matches)} findings. The scan found each of the {len(ours_)} packages the image's SBOM lists.", ""]
    if matches:
        lines += ["| Severity | " + " | ".join(states) + " |", "|---|" + "---|" * len(states)]
        for severity in SEVERITIES:
            if any(counts[(severity, state)] for state in states):
                lines += [f"| {severity} | " + " | ".join(str(counts[(severity, state)]) for state in states) + " |"]
        lines += [""]

    blocking = 0
    listed = [m for m in matches if rating(m)[0] in LISTED]
    if listed:
        lines += ["| Severity | Package | Version | Vulnerability | Fix |", "|---|---|---|---|---|"]
    for match in sorted(listed, key=lambda m: (rating(m)[0] != "Critical",
                                               m["artifact"]["name"], m["vulnerability"]["id"])):
        vulnerability, artifact = match["vulnerability"], match["artifact"]
        rated, by_nvd = rating(match)
        fix = vulnerability.get("fix", {})
        fixed = fix.get("state") == "fixed"
        ours_listed = listed_in(match, ours_)
        if fixed and rated == "Critical" and ours_listed:
            blocking += 1
        fix_text = ", ".join(fix.get("versions", [])) if fixed else fix.get("state", "unknown")
        package = artifact["name"] if ours_listed else f"{artifact['name']} (Debian's, not in the SBOM)"
        lines += [f"| {rated}{' (NVD)' if by_nvd else ''} | {package} | {artifact['version']}"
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
