"""Read the Worker version id from wrangler's structured output file.

wrangler appends one JSON object per line to the file named by WRANGLER_OUTPUT_FILE_PATH. Run as
``python3 -I wrangler_output.py FILE``: prints the id of the single ``version-upload`` entry, or exits 1.
"""

import json
import re
import sys
from pathlib import Path

UUID_RE = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


def version_id(path: Path, kind: str = "version-upload") -> str:
    """The ``version_id`` of the one ``kind`` entry in ``path``; anything else (none, several, a malformed
    id) is an error, because the id goes straight into a deploy command."""
    found = []
    for line in path.read_text().splitlines():
        if not line.strip():
            continue
        entry = json.loads(line)
        if isinstance(entry, dict) and entry.get("type") == kind:
            found.append(entry.get("version_id"))
    if len(found) != 1:
        raise ValueError(f"expected exactly one {kind} entry in {path}, found {len(found)}")
    if not isinstance(found[0], str) or not UUID_RE.fullmatch(found[0]):
        raise ValueError(f"{kind} entry has no valid version_id")
    return found[0]


if __name__ == "__main__":
    try:
        print(version_id(Path(sys.argv[1])))
    except (ValueError, OSError, IndexError) as err:
        print(f"wrangler_output: {err}", file=sys.stderr)
        sys.exit(1)
