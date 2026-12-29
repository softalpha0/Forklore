"""Rolls a real machine with two disks back. Both disks have to go back to the point with it, and the
old machine has to keep both as they were."""

import os
import subprocess

from shared import (
    Cluster, Failed, checked, compare, events_of, finish, forklore, inside, lines, log, run, start, tree, truth,
    until, writer, written,
)
from common import ENV, WORK

KEYS = {key: ENV[key] for key in ("VIRTAX_API", "VIRTAX_API_KEY")}
AT, LATER, LINES = 50, 60, 100
result = {"when": "disks", "source": "pipe", "hooks": os.environ["HOOKS"], "copies": 1, "ok": False}
wrong = []


def expect(what, found, wanted):
    log(what, found)
    if found != wanted:
        wrong.append(f"{what} {found}, not {wanted}")


def state(machine):
    """What is on the data disk, and only if that is mounted."""
    return inside(machine, "if grep -q ' /data ' /proc/mounts; then cat /data/state; else echo not mounted; fi").decode().strip()


def up_to(machine, line):
    inside(machine, f"echo {line} > /until.part && mv /until.part /truth.until")
    until(f"line {line}", lambda: written(machine) >= line)


try:
    cluster = Cluster()
    # Any disk with a file system will do.
    data = cluster.disk(cluster.image)
    old = start(cluster, "db", writer("pipe", LINES, 0), [], more=["--block", f"data={data}:/data"])
    inside(old, "echo before > /data/state && sync")
    expect("the data disk says:", state(old), "before")
    inside(old, f"echo {AT} > /truth.until; touch /start")
    until("the first lines in the store", lambda: len(lines(old)) >= AT)
    point = cluster.capture(old)
    cluster.ready(point)
    inside(old, "echo after > /data/state && sync")
    up_to(old, LATER)
    events = events_of({"": old})
    log(forklore("rollback", old, point, "--vx", str(WORK / "bin/vx"), env=KEYS))
    new = next(one["id"] for one in tree() if one["name"] == "db-back")
    expect("the new machine's data disk says:", state(new), "before")
    inside(new, "rm -f /truth.until")
    until("the end of its app", lambda: truth(new)[-1] == ["done"])
    until("all its lines", lambda: len(lines(new)) >= LINES)
    expect("undone lines:", next(one for one in tree() if one["id"] == old)["undone"], LATER - AT)

    # Started from its disks alone, it has to find both again.
    run("machine", "stop", new, "--wait")
    run("machine", "start", new, "--wait")
    expect("after a restart it says:", until("its data disk", lambda: state(new)), "before")
    run("machine", "start", old, "--wait")
    expect("the old machine's data disk says:", until("the old data disk", lambda: state(old)), "after")

    counts, faults, _ = compare(events | events_of({"": new}), lines("--all"))
    sound = checked()
    wrong += faults + sound["wrong"][:10]
    result |= {"machines": 2, **counts, "records": sound["records"], "wrong": wrong, "ok": not wrong}
except (Failed, subprocess.SubprocessError, StopIteration) as error:
    result |= {"error": repr(error), "wrong": wrong}
    log("FAILED", repr(error))
finish(result)
