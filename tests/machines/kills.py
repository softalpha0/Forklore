"""Kills one part of Forklore while an app writes, round after round, and counts what became of the lines.

  WHO     agent      in the machine, by the exact place in its code that WHERE names, or at any time
          collector  on the host, in the same way
          machine    its power is cut at any time, and it is started again
  WHERE   a place of apps/forklore/src/kill.rs, or any
  ROUNDS  how many

Each round has a machine of its own. Odd rounds log to a file, even ones through forklore run. In the
rounds with a kill at any time the machine is copied as well, before or after the kill.
"""

import csv
import os
import random
import subprocess
import time

from shared import (
    FILE, OUT, Cluster, Failed, agent, checked, compare, events_of, finish, inside, lines, log, run, show, start,
    tree, truth, until, writer,
)

WHO, WHERE, ROUNDS = os.environ["WHO"], os.environ["WHERE"], int(os.environ["ROUNDS"])
SEED = int(os.environ.get("SEED") or random.randrange(1 << 32))
LINES, PAUSE = 2000, 300
#: About as long as the app writes, in seconds.
WRITES = 0.9
HOST_ORDER = "/var/lib/forklore/kill"
chance = random.Random(SEED)


def kill_collector():
    subprocess.run(["sudo", "pkill", "-KILL", "-f", "[f]orklore collector"], check=True)


def arm(machine, times):
    """Has the program kill itself at the exact place."""
    order = f"{WHERE} {times}"
    if WHO == "agent":
        inside(machine, f"echo '{order}' > /run/kill.part && mv /run/kill.part /run/forklore-kill")
        return lambda: b"gone" in inside(machine, "test -e /run/forklore-kill || echo gone")
    script = f"echo '{order}' > {HOST_ORDER}.part && mv {HOST_ORDER}.part {HOST_ORDER}"
    subprocess.run(["sudo", "sh", "-c", script], check=True)
    return lambda: subprocess.run(["sudo", "test", "-e", HOST_ORDER]).returncode == 1


def of(machines):
    """The lines these machines have, each once."""
    kept = {}
    for machine in machines.values():
        for one in lines(machine):
            kept[one["repeat_of"] or one["hash"]] = one
    return list(kept.values())


def killed_part(cluster, number, source):
    """Kills the agent or the collector. Nothing may be lost, and nothing repeated without a mark."""
    original = start(cluster, f"round-{number}", writer(source, LINES, PAUSE), [FILE] if source == "file" else [])
    machines = {"original": original}
    try:
        if WHERE == "any":
            moments = {"kill": chance.uniform(0, WRITES), "copy": chance.uniform(0, WRITES)}
            inside(original, "touch /start")
            begun = time.monotonic()
            for what in sorted(moments, key=moments.get):
                time.sleep(max(0, begun + moments[what] - time.monotonic()))
                if what == "copy":
                    point = cluster.capture(original)
                elif WHO == "agent":
                    # While the machine is held still for the copy, nothing can be told to it.
                    until("the kill", lambda: agent(original, "KILL") or True, 10, 0.02)
                else:
                    kill_collector()
            machines["copy"] = cluster.copy(point, cluster.ready(point), f"round-{number}-copy")
        else:
            moments = {"times": chance.randint(1, 3)}
            died = arm(original, moments["times"])
            inside(original, "touch /start")
        for name, machine in machines.items():
            until(f"the end of {name}'s app", lambda: truth(machine)[-1] == ["done"], 60)
            until(f"all lines of {name}", lambda: len(lines(machine)) >= LINES, 120, 0.5)
        if WHERE != "any" and not died():
            raise Failed(f"nothing died at {WHERE}")
        counts, wrong, _ = compare(events_of(machines), of(machines))
        for name, machine in machines.items():
            if [one["body"] for one in lines(machine)] != [f"line {n}" for n in range(1, LINES + 1)]:
                wrong.append(f"{name}'s history is not lines 1 to {LINES}")
        if WHERE != "any" and counts["uncertain"]:
            wrong.append("lines are in doubt without a copy")
        return counts, moments, wrong
    finally:
        cluster.remove(*machines.values())


def last_heard(machine):
    return next((one["heard"] for one in tree() if one["id"] == machine), None)


def show_agent(machine):
    """What there is to see of an agent that did not report."""
    log(inside(machine, "ps; ls -l /run /var/lib/forklore-agent; df /; true").decode(errors="replace"))


def killed_machine(cluster, number, source):
    """Cuts the power. What was on the machine's disk may not be lost; what was in its memory is."""
    machine = start(cluster, f"round-{number}", writer(source, LINES, PAUSE), [FILE] if source == "file" else [])
    try:
        moments = {"kill": chance.uniform(0.05, WRITES)}
        inside(machine, "touch /start")
        time.sleep(moments["kill"])
        run("machine", "stop", machine, "--force", "--wait")
        before = {one["hash"] for one in lines(machine)}
        # Noted before the start: an agent with nothing left to send reports once, and may be quick.
        heard = last_heard(machine)
        run("machine", "start", machine, "--wait")
        quick = last_heard(machine) != heard
        try:
            until("a hello", lambda: last_heard(machine) != heard)
        except Failed:
            show_agent(machine)
            raise
        count = -1
        while count != (count := len(lines(machine))):
            time.sleep(2)
        kept = lines(machine)
        numbers = [int(one["body"].split()[1]) for one in kept]
        written = [int(line[0]) for line in truth(machine) if line[0].isdigit()]
        on_disk = []
        if source == "file":
            text = inside(machine, f"cat {FILE} 2>/dev/null; true").decode(errors="replace")
            on_disk = [int(line.split()[1]) for line in text.split("\n")[:-1]]
        certain = [n for n, one in zip(numbers, kept) if not one["uncertain"]]
        counts = {
            "lines_written": max([0, *written, *numbers]),
            "lines_stored": len(kept),
            "kept_twice_with_a_mark": len(numbers) - len(set(numbers)),
            "lost": len(set(on_disk) - set(numbers)),
            "repeated_without_a_mark": len(certain) - len(set(certain)),
            "uncertain": len(kept) - len(certain),
            "only_in_its_memory": max([0, *written, *numbers]) - max([0, *numbers]),
        }
        wrong = [f"{key}: {counts[key]}" for key in ("lost", "repeated_without_a_mark") if counts[key]]
        if sorted(set(numbers)) != list(range(1, len(set(numbers)) + 1)):
            wrong.append("there is a gap in the stored lines")
        if before - {one["hash"] for one in kept}:
            wrong.append("lines that were stored before are gone")
        return counts | {"reported_before_the_start_returned": int(quick)}, moments, wrong
    finally:
        cluster.remove(machine)


result = {"who": WHO, "where": WHERE, "seed": SEED, "rounds_wanted": ROUNDS, "ok": False}
rounds, wrong = [], []
try:
    cluster = Cluster()
    for number in range(1, ROUNDS + 1):
        source = "file" if number % 2 else "pipe"
        one = {"round": number, "source": source}
        try:
            counts, moments, faults = (killed_machine if WHO == "machine" else killed_part)(cluster, number, source)
            one |= {key: round(value, 3) for key, value in moments.items()} | counts
        except Failed as error:
            faults = [f"not finished: {error}"]
        one["ok"] = not faults
        rounds.append(one)
        wrong += [f"round {number} ({source}): {fault}" for fault in faults]
        log(one, *faults)
    sound = checked()
    wrong += sound["wrong"][:10]
    sums = [
        "lines_written", "lines_stored", "kept_twice_with_a_mark", "lost", "repeated_without_a_mark", "uncertain",
        "only_in_its_memory", "reported_before_the_start_returned",
    ]
    result |= {
        "rounds": len(rounds),
        "rounds_ok": sum(one["ok"] for one in rounds),
        **{key: sum(one.get(key, 0) for one in rounds) for key in sums},
        "wrong": wrong,
        "ok": not wrong,
    }
except (Failed, subprocess.SubprocessError) as error:
    result["error"] = str(error)
    log("FAILED", error)
if rounds:
    keys = list(dict.fromkeys(key for one in rounds for key in one))
    with open(OUT / "rounds.csv", "w", newline="") as file:
        table = csv.DictWriter(file, keys)
        table.writeheader()
        table.writerows(rounds)
    show(OUT / "rounds.csv")
finish(result)
