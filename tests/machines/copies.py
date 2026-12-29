"""Forklore on real copied machines, held against what the test app really wrote.

  WHEN    unsent  the lines are in the agent's queue, and the collector is held still
          unread  the lines are in the pipe or the file, and the agent is held still
          backlog the agent has seen a long file whole, but has not taken all its lines yet
          rotate  the log is renamed, the app writes to a new one, and the copy comes at once
          moved   the app writes to a file elsewhere, and after the copy that is moved to the log's place
          replaced the log grows and is replaced while the agent is held, and that is then killed
          full    the machine's disk is nearly full while the app writes, and has room again later
          sleep   the machine hibernates with unsent lines, and wakes
          busy    the app writes on while it is copied
          levels  a copy of a copy of a copy, and the original is removed before it sent anything
          missed  a copy of a copy of a copy, each made before the agent of the one above ran
  SOURCE  pipe (forklore run) or file (a followed log file)
  COPIES  how many
  HOOKS   on or off, as services.sh set them

The app notes beside each line the generation it wrote it in. The real events are the distinct
(line, generation) pairs over all machines. From that this counts:
  lost              events no stored line stands for
  repeated          lines stored more than once, or under a wrong generation, with no mark on them
  uncertain         lines kept with a mark
"""

import collections
import os
import subprocess
import time

from shared import (
    FILE, OUT, Cluster, Failed, agent, ask, checked, collector, compare, events_of, finish, forklore, inside, lines,
    log, run, show, start, tree, truth, until, writer, written,
)

WHEN, SOURCE, HOOKS = os.environ["WHEN"], os.environ["SOURCE"], os.environ["HOOKS"]
COPIES = int(os.environ["COPIES"])
BUSY = WHEN == "busy"
FIRST, LINES, PAUSE = {"busy": (4000, 20000, 200), "backlog": (40000, 40100, 0), "full": (50, 20000, 0)}.get(WHEN, (50, 100, 0))
#: The last line that is written before the copy, when the log is rotated after line FIRST.
TURNED = 60
#: Where the app writes until its file is put in place whole.
STAGED = "/var/log/staged.log"


def app(cluster):
    """The original. Its app stops after FIRST lines, unless it is busy."""
    if WHEN == "moved":
        what = f"/writer {LINES} {PAUSE} /truth {STAGED}"
    elif WHEN == "backlog":
        what = f"/writer {LINES} {PAUSE} /truth {STAGED} 100"
    else:
        what = writer(SOURCE, LINES, PAUSE)
    return start(cluster, "original", what, [FILE] if SOURCE == "file" else [])


result = {"when": WHEN, "source": SOURCE, "copies": COPIES, "hooks": HOOKS, "ok": False}
wrong = []
try:
    cluster = Cluster()
    original = app(cluster)
    machines, parents = {"original": original}, {}
    if WHEN in ("unsent", "levels", "sleep"):
        collector("STOP")
    if WHEN == "unread":
        if SOURCE == "file":
            agent(original, "STOP")
        else:
            # The runner needs the agent once, to attach. It holds no line then.
            inside(original, "touch /truth.wait /start")
            until("the pipes", lambda: inside(original, "pgrep -f '^/writer' || true"))
            agent(original, "STOP")
    # Unless it is busy, the app writes FIRST lines and waits, until the copies are there.
    until_first = "" if BUSY else f"echo {FIRST} > /truth.until; "
    inside(original, f"{until_first}rm -f /truth.wait; touch /start")
    until("the first lines", lambda: written(original) >= FIRST, 120)
    log("the original wrote", written(original), "lines")

    if WHEN == "backlog":
        # Seen whole at the first look, and taken piece by piece: held still in the middle of it.
        inside(original, f"mv {STAGED} {FILE}; sleep 0.1; echo STOP > /run/hold")
        agent(original, "STOP")

    if WHEN == "rotate":
        until("the first lines in the store", lambda: len(lines(original)) >= FIRST)
        # The agent holds on to the old file for a second, and the copy has to come before that.
        inside(original, f"mv {FILE} {FILE}.1; echo {TURNED} > /until.part; mv /until.part /truth.until; "
                         f"while [ $(wc -l < /truth) -lt {TURNED} ]; do sleep 0.01; done")
    if WHEN == "replaced":
        until("the first lines in the store", lambda: len(lines(original)) >= FIRST)
        agent(original, "STOP")
        write = "echo {0} > /until.part; mv /until.part /truth.until; while [ $(wc -l < /truth) -lt {0} ]; do sleep 0.01; done"
        inside(original, f"{write.format(TURNED)}; mv {FILE} {FILE}.1; {write.format(TURNED + 10)}")
    if WHEN == "full":
        # Taken, not written: how long that takes does not depend on the runner's disk.
        inside(original, "fallocate -l $(( $(df -Pm / | awk 'NR==2{print $4}') - 16 ))m /filler; "
                         "df -Pm /; rm -f /truth.until")
        stalled = until("the app to wait", lambda: (now := written(original)) and not time.sleep(2) and now == written(original) and now, 30)
        log("with 16 MiB free on its disk, the app waits after", stalled, "lines, and the store has", len(lines(original)))
        if stalled >= LINES:
            wrong.append("the app did not wait: the disk was not full enough")
        inside(original, "rm /filler")

    if WHEN == "missed":
        until("the first lines in the store", lambda: len(lines(original)) >= FIRST)
        agent(original, "STOP")

    if WHEN == "sleep":
        run("machine", "hibernate", original, "--wait")
        run("machine", "wake", original, "--wait")
        until("the machine to be awake", lambda: written(original) >= FIRST)

    if WHEN in ("levels", "missed"):
        above = "original"
        for level in range(1, COPIES + 1):
            name = f"level-{level}"
            point = cluster.capture(machines[above])
            machines[name] = cluster.copy(point, cluster.ready(point), name)
            parents[machines[name]] = machines[above]
            above = name
        if WHEN == "levels":
            gone = machines.pop("original")
            cluster.remove(gone)
            log("the original is removed, and had sent nothing")
    else:
        point = cluster.capture(original)
        boot = cluster.ready(point)
        for number in range(COPIES):
            name = f"copy-{number + 1}"
            machines[name] = cluster.copy(point, boot, name)
            parents[machines[name]] = original
    if WHEN in ("unread", "backlog", "missed"):
        for machine in machines.values():
            agent(machine, "CONT")
    if WHEN == "replaced":
        # A held agent has the old file open. The one that is started in its place has not.
        for machine in machines.values():
            agent(machine, "KILL")
        for machine in machines.values():
            # What the app writes after the new agent's first look is in no doubt.
            until("the rest of both files in the store", lambda: len(lines(machine)) >= TURNED + 10)
    if WHEN == "moved":
        for machine in machines.values():
            inside(machine, f"mv {STAGED} {FILE}")
    if WHEN in ("unsent", "levels", "sleep"):
        collector("CONT")
    for machine in machines.values():
        inside(machine, "rm -f /truth.until")
    for name, machine in machines.items():
        until(f"the end of {name}'s app", lambda: truth(machine)[-1] == ["done"], 180, 1)
        if SOURCE == "pipe":
            until(f"the end of {name}'s runner", lambda: inside(machine, "cat /ended").strip() == b"0", 60, 1)
        until(f"all lines of {name}", lambda: len(lines(machine)) >= LINES, 120, 1)

    events = events_of(machines)
    for name, machine in machines.items():
        # A machine's own history: every line it lived through, once, in order.
        history = [one["body"] for one in lines(machine)]
        if history != [f"line {n}" for n in range(1, LINES + 1)]:
            counted = collections.Counter(history)
            wrong.append(f"{name}'s history is not lines 1 to {LINES}: {len(history)} lines, {len(counted)} distinct")

    kept = lines("--all")
    counts, faults, doubtful = compare(events, kept)
    wrong += faults
    sound, drawn_tree = checked(), tree()
    wrong += sound["wrong"][:10]
    drawn = {one["id"]: (one["parent"], one["missed_between"]) for one in drawn_tree}
    for machine, parent in parents.items():
        above, missed = drawn.get(machine, (None, False))
        # Copied before its agent ran, a machine cannot be known. Then the tree has to say so.
        nearest = parents.get(parent)
        while missed and nearest and nearest != above:
            nearest = parents.get(nearest)
        if above != (nearest if missed else parent):
            wrong.append(f"the tree has {machine} under {above} (missed: {missed}), not {parent}")
    missed = sum(missed for _, missed in drawn.values())
    rescued = sum(one["rescued"] for one in drawn_tree)
    if WHEN == "levels" and rescued < FIRST:
        wrong.append(f"only {rescued} of the original's {FIRST} lines were delivered by a copy")
    # A case that did not come about proves nothing.
    if WHEN == "backlog" and not sound["repeats"]:
        wrong.append("no line was left to be proved the same: the agent was not held in the middle")
    if WHEN == "unread" and sum(doubtful.values()) < FIRST * COPIES:
        wrong.append(f"only {sum(doubtful.values())} lines were in doubt: the agent was not held in time")
    if WHEN == "rotate" and sum(doubtful[f"line {n}"] for n in range(FIRST + 1, TURNED + 1)) != (TURNED - FIRST) * COPIES:
        wrong.append("the copy came after the agent had let the old file go")
    expected = {"moved": FIRST * COPIES, "replaced": (TURNED + 10 - FIRST) * COPIES}.get(WHEN)
    if expected is not None and sum(doubtful.values()) != expected:
        # The original's own lines are in no doubt, and neither is what a copy writes later.
        wrong.append(f"{sum(doubtful.values())} lines are in doubt, not {expected}")
    if WHEN == "missed" and missed != COPIES - 1:
        wrong.append(f"{missed} copies say that one before them was missed, not {COPIES - 1}")
    if WHEN == "full" and doubtful:
        wrong.append("lines are in doubt without a copy")
    result |= {
        "machines": len(machines),
        **counts,
        "proven_repeats_shown_once": sound["repeats"],
        "delivered_by_a_copy": rescued,
        "copies_under_the_nearest_known_one": missed,
        "records": sound["records"],
        "reasons": dict(collections.Counter(why for one in kept for why in one["uncertain"])),
        "wrong": wrong,
        "ok": not wrong,
    }
    last = list(machines.values())[-1]
    for name, text in (
        ("tree.txt", forklore("tree")),
        ("check.txt", forklore("check", good=(0, 1))),
        ("logs-of-the-last-copy.txt", "".join(forklore("logs", last).splitlines(True)[: 2 * 100])),
    ):
        (OUT / name).write_text(text)
        show(OUT / name)
    if LINES <= 100:
        (OUT / "all-lines.jsonl").write_text(forklore("logs", "--all", "--json"))
        show(OUT / "all-lines.jsonl")
except (Failed, subprocess.SubprocessError) as error:
    result["error"] = str(error)
    log("FAILED", error)
    for name, machine in locals().get("machines", {}).items():
        try:
            log(name, ask("machine", "get", machine).get("phase"), inside(machine, "ps; ls -la / /run /var/lib/forklore-agent; tail -3 /truth").decode())
            log(run("machine", "logs", machine, timeout=20).decode(errors="replace")[-3000:])
        except Failed as other:
            log(name, other)
finish(result)
