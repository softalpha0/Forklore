"""Prints the README's results table from saved runs: tests/machines/table.py evidence/run-ID"""

import json
import pathlib
import sys

NAMES = {
    ("unsent", "pipe"): "Unsent lines, pipe",
    ("unsent", "file"): "Unsent lines, file",
    ("unread", "pipe"): "Unread, not seen by the agent, pipe",
    ("unread", "file"): "Unread, not seen by the agent, file",
    ("backlog", "file"): "Unread, but seen by the agent, file",
    ("rotate", "file"): "Log rotated just before the copy, file",
    ("busy", "pipe"): "App writes on during the copy, pipe",
    ("busy", "file"): "App writes on during the copy, file",
    ("levels", "pipe"): "Copy of a copy of a copy, original removed",
    ("missed", "pipe"): "Copy of a copy of a copy, before any agent ran",
    ("full", "pipe"): "Disk nearly full, then room again, pipe",
}
found = [json.loads(path.read_text()) for path in pathlib.Path(sys.argv[1]).glob("*/result.json")]
order = list(NAMES)
found = [one for one in found if (one["when"], one["source"]) in NAMES]
found.sort(key=lambda one: (order.index((one["when"], one["source"])), one["hooks"], one["copies"]))
print("| Case | Copies | Hooks | Lines written | Lines stored | Lost | Repeated without a mark | Uncertain |")
print("|---|---|---|---|---|---|---|---|")
for one in found:
    keys = ("lines_written", "lines_stored", "lost", "repeated_without_a_mark", "uncertain")
    cells = [f"{one[key]:,}" for key in keys] if "lines_stored" in one else ["failed", "", "", "", ""]
    print("|", " | ".join([NAMES[one["when"], one["source"]], str(one["copies"]), one["hooks"], *cells]), "|")
