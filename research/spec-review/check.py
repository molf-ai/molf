"""Reproduce document-level counterexamples without starting the application."""

import json
import re
from pathlib import Path


root = Path(__file__).resolve().parents[2]
rows = [[index, [["x" * 120, None, None]]] for index in range(40)]
screen = {
    "session": 1,
    "generation": 1,
    "cols": 120,
    "rows_total": 40,
    "full": True,
    "scroll": 0,
    "rows": rows,
}
print("Synthetic full-screen JSON bytes:", len(json.dumps(screen, separators=(",", ":")).encode()))
ids = re.findall(r"^\*\*(P\d+)\.", (root / "docs/spec/projects.md").read_text(), re.M)
print("Duplicate project requirement IDs:", sorted({key for key in ids if ids.count(key) > 1}))
