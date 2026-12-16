"""Record what a released program was built with in its SBOM (#537).

    python3 -I release-sbom-built-with.py <program.cdx.json> <built-with>

<built-with> is `release-build.sh built-with <arch>`: the build root's
packages, from its pins. They aren't among the crates the program is built
from, so they're nested in the program's own component, as the Room image's
SBOM nests its supervisor's (room-image-sbom.py). A program holds startup
objects from libc6-dev and libgcc, and nothing of the compiler or linker.
"""

import json
import sys
from pathlib import Path
from urllib.parse import quote

sbom = Path(sys.argv[1])
document = json.loads(sbom.read_text(encoding="utf-8"))
built_with = []
for line in Path(sys.argv[2]).read_text(encoding="utf-8").splitlines():
    name, version, arch = line.split("\t")
    purl = f"pkg:deb/debian/{name}@{quote(version, safe='')}?arch={arch}"
    built_with.append({
        "type": "library", "bom-ref": purl, "name": name, "version": version,
        "scope": "excluded" if name.startswith(("binutils", "gcc-")) else "required",
        "purl": purl,
    })
if not built_with:
    sys.exit("release SBOM: nothing says what the program was built with")
document["metadata"]["component"].setdefault("components", []).extend(built_with)
sbom.write_text(json.dumps(document, indent=2) + "\n", encoding="utf-8")
