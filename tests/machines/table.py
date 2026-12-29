"""Prints the README's tables from saved runs.

  tests/machines/table.py evidence/run-ID                   the cases, and the kill tests
  tests/machines/table.py evidence/run-ID evidence/run-ID   the same, and Fluent Bit's run beside it
"""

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
    ("moved", "file"): "Log moved into place after the copy, file",
    ("replaced", "file"): "Log replaced while no agent ran, file",
    ("busy", "pipe"): "App writes on during the copy, pipe",
    ("busy", "file"): "App writes on during the copy, file",
    ("levels", "pipe"): "Copy of a copy of a copy, original removed",
    ("missed", "pipe"): "Copy of a copy of a copy, before any agent ran",
    ("sleep", "pipe"): "Machine sleeps and wakes, then is copied, pipe",
    ("story", "pipe"): "All in one: rescue, copies, two rollbacks",
    ("disks", "pipe"): "Rollback of a machine with two disks",
    ("full", "pipe"): "Disk nearly full, then room again, pipe",
}
PLACES = {
    "agent-taken": "Agent, before a line is in its queue",
    "agent-queued": "Agent, after a line is in its queue",
    "agent-answers": "Agent, before its answer leaves",
    "agent-asked": "Agent, before it lets confirmed lines go",
    "agent-deleted": "Agent, after it let confirmed lines go",
    "collector-received": "Collector, before lines are stored",
    "collector-storing": "Collector, while lines are stored",
    "collector-stored": "Collector, before it confirms",
    "collector-confirmed": "Collector, after it confirmed",
}
ANY = {"agent": "Agent, at any time", "collector": "Collector, at any time", "machine": "Machine, power cut at any time"}
COUNTS = ("lines_written", "lines_stored", "lost", "repeated_without_a_mark", "uncertain")


def results(run):
    return [json.loads(path.read_text()) for path in pathlib.Path(run).glob("*/result.json")]


def table(head, rows):
    print("| " + " | ".join(head) + " |", "|" + "---|" * len(head), sep="\n")
    for row in rows:
        print("| " + " | ".join(f"{cell:,}" if isinstance(cell, int) else str(cell) for cell in row) + " |")
    print()


def counts(one, keys=COUNTS):
    return [one.get(key, "failed" if key == keys[0] else "") for key in keys]


ours = results(sys.argv[1])
order = list(NAMES)
cases = [one for one in ours if (one.get("when"), one.get("source")) in NAMES]
cases.sort(key=lambda one: (order.index((one["when"], one["source"])), one["hooks"], one["copies"]))
table(
    ["Case", "Copies", "Hooks", "Lines written", "Lines stored", "Lost", "Repeated without a mark", "Uncertain"],
    [[NAMES[one["when"], one["source"]], one["copies"], one["hooks"], *counts(one)] for one in cases],
)
kills = {one["who"] if one["where"] == "any" else one["where"]: one for one in ours if "who" in one}
if kills:
    table(
        ["Killed", "Times", "Lines written", "Lines stored", "Lost", "Repeated without a mark", "Uncertain"],
        [[name, kills[key].get("rounds", 0), *counts(kills[key])] for key, name in (PLACES | ANY).items() if key in kills],
    )
if len(sys.argv) > 2:
    rows = []
    pairs = {(one["when"], one["copies"]): one for one in cases if one["hooks"] == "off" and one["source"] == "file"}
    pairs |= {(one["when"], one["copies"]): one for one in cases if one["hooks"] == "off" and (one["when"], one["copies"]) not in pairs}
    theirs = results(sys.argv[2])
    names = {when: name.split(",")[0] for (when, _), name in NAMES.items()} | {"unread": "Unread lines"} | ANY
    names |= {"central": "Collector, at any time", "levels": NAMES["levels", "pipe"]}
    theirs.sort(key=lambda one: (list(names).index(one["when"]), one["copies"]))
    for one in theirs:
        own = pairs.get((one["when"], one["copies"])) or kills.get({"central": "collector"}.get(one["when"], one["when"]), {})
        keys = ("lost", "repeated_without_a_mark")
        times = f"{one['copies']} copies" if one["copies"] else f"{one.get('rounds', 0)} kills"
        rows.append([names[one["when"]], times, *counts(one, keys), *counts(own, keys), own.get("kept_twice_with_a_mark", "")])
    table(
        ["Case", "", "Fluent Bit: lost", "repeated, no mark", "Forklore: lost", "repeated, no mark", "kept twice, marked"], rows
    )
