"""Fluent Bit through the same cases as Forklore, on the same kind of machines, with the same test app.

  WHEN    unsent  the central one is down while the app writes, and starts after the copies are made
          unread  the one in the machine is held still while the app writes, and goes on in every copy
          rotate  the log is renamed, the app writes to a new one, and the copy comes at once
          busy    the app writes on while it is copied
          levels  a copy of a copy of a copy, and the original is removed before it sent anything
          agent, central, machine  no copy: that one is killed while the app writes, ROUNDS times
  COPIES  how many

Its lines do not say which machine they are from, so they are counted by their text alone: a line that
was written 6 times, once in each of 6 machines, should arrive 6 times. More are repeats, fewer are
lost. This is to its advantage: a lost and a repeated line of the same text cancel out.
"""

import collections
import json
import os
import pathlib
import random
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "machines"))
from shared import FILE, OUT, Cluster, Failed, ask, events_of, finish, inside, log, run, show, truth, until, written
from common import ADDRESS

WHEN, COPIES, ROUNDS = os.environ["WHEN"], int(os.environ["COPIES"]), int(os.environ["ROUNDS"])
SEED = int(os.environ.get("SEED") or random.randrange(1 << 32))
FIRST, LINES, PAUSE = {"busy": (4000, 20000, 200)}.get(WHEN, (50, 100, 0))
TURNED = 60
ARRIVED = OUT / "central/lines.jsonl"
chance = random.Random(SEED)


def central(what):
    subprocess.run(["docker", what, "central"], check=True, capture_output=True)


def arrived(since=0):
    if not ARRIVED.exists():
        return []
    subprocess.run(["sudo", "chmod", "-R", "a+rX", OUT / "central"], check=True)
    lines = ARRIVED.read_text(errors="replace").split("\n")[:-1]
    return [json.loads(line)["log"] for line in lines[since:]]


def settled(since=0, quiet=15):
    """What arrived, once nothing more has come for a while. No try waits longer than 5 s for the next."""
    count, last = -1, time.monotonic()
    while time.monotonic() - last < quiet:
        if (now := len(arrived(since))) != count:
            count, last = now, time.monotonic()
        time.sleep(1)
    return arrived(since)


def start(cluster, name, count, pause):
    """A machine with Fluent Bit, which is started again when it ends, and the app, which runs once."""
    script = (
        f"mkdir -p /var/lib/fluent-bit /var/log; export CENTRAL={ADDRESS} HOSTNAME={name}; "
        "(while :; do /fluent-bit/bin/fluent-bit -c /fluent-bit/etc/agent.yaml >> /fluent-bit.log 2>&1 & "
        "echo $! > /pid; wait; sleep 1; done) & "
        f"if [ ! -e /ended ]; then while [ ! -e /start ]; do sleep 0.05; done; touch /ended; "
        f"/writer {count} {pause} /truth {FILE}; fi; exec sleep 1000000"
    )
    made = ask(
        "machine", "create", cluster.disk(cluster.image), "--name", name, "--memory", "256M",
        "--net", f"eth0={cluster.network}", "--command", "/bin/sh", "--command", "-c", "--command", script, "--wait",
    )["id"]
    until("Fluent Bit", lambda: b"stream processor started" in inside(made, "cat /fluent-bit.log"))
    return made


def signal(machine, what):
    inside(machine, f"kill -{what} $(cat /pid)")


def count(events, got):
    should = collections.Counter(body for body, _ in events)
    came = collections.Counter(got)
    return {
        "lines_written": sum(should.values()),
        "lines_stored": sum(came.values()),
        "lost": sum((should - came).values()),
        "repeated_without_a_mark": sum((came - should).values()),
    }


def copies(cluster):
    original = start(cluster, "original", LINES, PAUSE)
    machines, events = {"original": original}, set()
    if WHEN not in ("unsent", "levels"):
        central("start")
    if WHEN == "unread":
        signal(original, "STOP")
    until_first = "" if WHEN == "busy" else f"echo {FIRST} > /truth.until; "
    inside(original, f"{until_first}touch /start")
    until("the first lines", lambda: written(original) >= FIRST, 120)
    if WHEN in ("unsent", "levels"):
        # Its queue is on disk, and it has tried and failed.
        until("a try", lambda: b"failed to flush chunk" in inside(original, "cat /fluent-bit.log"))
    if WHEN == "rotate":
        until("the first lines to arrive", lambda: len(arrived()) >= FIRST)
        inside(original, f"mv {FILE} {FILE}.1; echo {TURNED} > /until.part; mv /until.part /truth.until; "
                         f"while [ $(wc -l < /truth) -lt {TURNED} ]; do sleep 0.01; done")
    if WHEN == "levels":
        above = original
        for level in range(1, COPIES + 1):
            point = cluster.capture(above)
            above = machines[f"level-{level}"] = cluster.copy(point, cluster.ready(point), f"level-{level}")
        cluster.remove(machines.pop("original"))
    else:
        point = cluster.capture(original)
        boot = cluster.ready(point)
        for number in range(1, COPIES + 1):
            machines[f"copy-{number}"] = cluster.copy(point, boot, f"copy-{number}")
    if WHEN == "unread":
        for machine in machines.values():
            signal(machine, "CONT")
    if WHEN in ("unsent", "levels"):
        central("start")
    for machine in machines.values():
        inside(machine, "rm -f /truth.until")
    for name, machine in machines.items():
        until(f"the end of {name}'s app", lambda: truth(machine)[-1] == ["done"], 180, 1)
    got = settled()
    for name, machine in machines.items():
        (OUT / f"{name}.log").write_bytes(inside(machine, "cat /fluent-bit.log"))
    return {"machines": len(machines)} | count(events | events_of(machines), got)


def kills(cluster):
    central("start")
    rounds = []
    for number in range(1, ROUNDS + 1):
        since = len(arrived())
        machine = start(cluster, f"round-{number}", 2000, 300)
        moment = chance.uniform(0.05, 0.9)
        inside(machine, "touch /start")
        time.sleep(moment)
        if WHEN == "agent":
            signal(machine, "KILL")
        elif WHEN == "central":
            central("kill")
            central("start")
        else:
            run("machine", "stop", machine, "--force", "--wait")
            run("machine", "start", machine, "--wait")
        if WHEN == "machine":
            # The app does not start again. What it had written to the disk should arrive.
            until("the machine", lambda: inside(machine, "echo yes"))
            text = inside(machine, f"cat {FILE} 2>/dev/null; true").decode(errors="replace")
            events = {(line, ()) for line in text.split("\n")[:-1]}
        else:
            until("the end of the app", lambda: truth(machine)[-1] == ["done"], 60)
            events = events_of({"": machine})
        one = {"round": number, "kill": round(moment, 3)} | count(events, settled(since))
        rounds.append(one)
        log(one)
        cluster.remove(machine)
    (OUT / "rounds.jsonl").write_text("".join(json.dumps(one) + "\n" for one in rounds))
    show(OUT / "rounds.jsonl")
    keys = ("lines_written", "lines_stored", "lost", "repeated_without_a_mark")
    return {
        "rounds": len(rounds), "rounds_with_a_loss": sum(one["lost"] > 0 for one in rounds),
        "rounds_with_a_repeat": sum(one["repeated_without_a_mark"] > 0 for one in rounds),
        **{key: sum(one[key] for one in rounds) for key in keys},
    }


result = {
    "sender": "fluent-bit", "version": (OUT / "version.txt").read_text().split("\n")[0], "when": WHEN,
    "source": "file", "copies": COPIES, "seed": SEED, "ok": False,
}
try:
    # virtax makes disks only from public registries, and from those it has a sign-in for. The one on
    # this runner asks for none, so what these say does not matter.
    run("registry-credential", "create", f"{ADDRESS}:5000", "--username", "none", "--password-stdin", stdin=b"none")
    cluster = Cluster([f"{ADDRESS}:5000/fluent-bit:test"])
    # Green when the case ran to its end, whatever it found.
    result |= (kills if WHEN in ("agent", "central", "machine") else copies)(cluster) | {"ok": True}
except (Failed, subprocess.SubprocessError) as error:
    result["error"] = str(error)
    log("FAILED", error)
finish(result)
