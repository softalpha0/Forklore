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

The central one is in a machine of its own on the same network, as virtax lets no machine reach the
server's own addresses. Each case first has all lines of one more machine arrive, once each. If they do
not, the setup is broken and the case fails, so a broken setup is never counted as a loss.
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
chance = random.Random(SEED)


class Central:
    """The Fluent Bit that every machine sends to. It runs while there is no /held."""

    def __init__(self, cluster):
        script = (
            "mkdir -p /data; while :; do while [ -e /held ]; do sleep 0.05; done; "
            "/fluent-bit/bin/fluent-bit -c /fluent-bit/etc/central.yaml >> /fluent-bit.log 2>&1 & "
            "echo $! > /pid; wait; done"
        )
        self.machine = ask(
            "machine", "create", cluster.disk(cluster.image), "--name", "central", "--memory", "512M",
            "--net", f"eth0={cluster.network}",
            "--command", "/bin/sh", "--command", "-c", "--command", script, "--wait",
        )["id"]
        self.up()
        said = inside(self.machine, "ip -4 -o addr show dev eth0").decode()
        self.address = said.split("inet ")[1].split("/")[0]

    def up(self):
        # Something listens on port 24224.
        listens = "grep ':5EA0 00000000:0000 0A' /proc/net/tcp; true"
        until("the central Fluent Bit", lambda: inside(self.machine, listens))

    def start(self):
        inside(self.machine, "rm -f /held")
        self.up()

    def stop(self):
        gone = "while kill -0 $(cat /pid) 2>/dev/null; do sleep 0.05; done"
        inside(self.machine, f"touch /held; kill -TERM $(cat /pid); {gone}")

    def kill(self):
        inside(self.machine, "kill -KILL $(cat /pid)")

    def count(self):
        return int(inside(self.machine, "cat /data/lines.jsonl 2>/dev/null | wc -l"))

    def lines(self, since):
        text = inside(self.machine, f"tail -n +{since + 1} /data/lines.jsonl 2>/dev/null; true")
        return [json.loads(line)["log"] for line in text.decode(errors="replace").split("\n")[:-1]]


def queued(machine):
    """The parts that a Fluent Bit still has on disk. It deletes each when the other side has it."""
    return int(inside(machine, "find /var/lib/fluent-bit/storage /data/storage -name '*.flb' 2>/dev/null | wc -l"))


def complaints(machine):
    said = inside(machine, "cat /fluent-bit.log").decode(errors="replace").splitlines()
    return [line for line in said if any(word in line for word in ("[error]", "[ warn]", "[cio", "backlog"))]


def settled(central, since, machines, quiet=15, longest=1500):
    """What arrived, once nothing more came for a while and nobody has anything left to send.

    A copy has the connections of its original in memory. Nobody answers on them, and it can take the
    kernel a quarter of an hour to give one up. Until then lines are late, not lost, so this waits.
    """
    seen, begin = -1, time.monotonic()
    last = begin
    while time.monotonic() - begin < longest:
        if (now := central.count()) != seen:
            seen, last = now, time.monotonic()
        if time.monotonic() - last >= quiet and not any(queued(one) for one in [central.machine, *machines]):
            break
        time.sleep(1)
    left = {one: parts for one in machines if (parts := queued(one))}
    for one, parts in left.items():
        log("parts still on the disk and not sent:", parts, *(f"\n  {line}" for line in complaints(one)[-6:]))
    waited = {"seconds_until_the_last_line": round(last - begin), "parts_never_sent": sum(left.values())}
    return central.lines(since), waited


def start(cluster, central, name, count, pause):
    """A machine with Fluent Bit, which is started again when it ends, and the app, which runs once."""
    script = (
        f"mkdir -p /var/lib/fluent-bit /var/log; export CENTRAL={central.address} HOSTNAME={name}; "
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


def proven(cluster, central):
    """Without a copy or a kill, every line of a machine arrives once. Without this no case counts."""
    machine = start(cluster, central, "control", 50, 0)
    inside(machine, "touch /start")
    until("all lines of an undisturbed machine", lambda: central.count() >= 50)
    found = count(events_of({"control": machine}), settled(central, 0, [machine], 5)[0])
    log("undisturbed:", found)
    if found["lost"] or found["repeated_without_a_mark"] or found["lines_stored"] != 50:
        raise Failed(f"the setup is broken: {found}")
    cluster.remove(machine)
    return 50


def copies(cluster, central, since):
    if WHEN in ("unsent", "levels"):
        central.stop()
    original = start(cluster, central, "original", LINES, PAUSE)
    machines, events = {"original": original}, set()
    if WHEN == "unread":
        signal(original, "STOP")
    until_first = "" if WHEN == "busy" else f"echo {FIRST} > /truth.until; "
    inside(original, f"{until_first}touch /start")
    until("the first lines", lambda: written(original) >= FIRST, 120)
    if WHEN in ("unsent", "levels"):
        # Its queue is on disk, and it has tried and failed.
        until("a try", lambda: b"failed to flush chunk" in inside(original, "cat /fluent-bit.log"))
    if WHEN == "rotate":
        until("the first lines to arrive", lambda: central.count() >= since + FIRST)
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
        central.start()
    for machine in machines.values():
        inside(machine, "rm -f /truth.until")
    for name, machine in machines.items():
        until(f"the end of {name}'s app", lambda: truth(machine)[-1] == ["done"], 180, 1)
    got, waited = settled(central, since, machines.values())
    for name, machine in machines.items():
        said = inside(machine, "cat /fluent-bit.log")
        (OUT / f"{name}.log").write_bytes(said)
        bad = [line for line in said.decode(errors="replace").splitlines() if "[error]" in line or "[ warn]" in line]
        log(name, "said", len(bad), "warnings and errors, the last ones:", *(f"\n  {line}" for line in bad[-4:]))
    found = count(events | events_of(machines), got)
    if found["lost"]:
        short = collections.Counter(body for body, _ in events | events_of(machines)) - collections.Counter(got)
        numbers = sorted(int(body.split()[1]) for body in short)
        log("lost:", len(numbers), "different lines, from", numbers[0], "to", numbers[-1])
    return {"machines": len(machines)} | found | waited


def kills(cluster, central, since):
    rounds = []
    for number in range(1, ROUNDS + 1):
        since = central.count()
        machine = start(cluster, central, f"round-{number}", 2000, 300)
        moment = chance.uniform(0.05, 0.9)
        inside(machine, "touch /start")
        time.sleep(moment)
        if WHEN == "agent":
            signal(machine, "KILL")
        elif WHEN == "central":
            central.kill()
        else:
            run("machine", "stop", machine, "--force", "--wait")
            run("machine", "start", machine, "--wait")
        if WHEN == "machine":
            # The app does not start again. What is in the log on the disk should arrive.
            until("the machine", lambda: inside(machine, "echo yes"))
            text = inside(machine, f"cat {FILE} 2>/dev/null; true").decode(errors="replace")
            events = {(line, ()) for line in text.split("\n")[:-1]}
        else:
            until("the end of the app", lambda: truth(machine)[-1] == ["done"], 60)
            events = events_of({"": machine})
        # No copy, so no dead connection. It tries again at least every 5 s.
        got, waited = settled(central, since, [machine], longest=45)
        if WHEN == "machine":
            # A line can have left the machine before the log itself was on the disk. The app wrote it.
            events |= {(line, ()) for line in got}
        one = {"round": number, "kill": round(moment, 3)} | count(events, got)
        one["parts_never_sent"] = waited["parts_never_sent"]
        rounds.append(one)
        log(one)
        cluster.remove(machine)
    (OUT / "rounds.jsonl").write_text("".join(json.dumps(one) + "\n" for one in rounds))
    show(OUT / "rounds.jsonl")
    keys = ("lines_written", "lines_stored", "lost", "repeated_without_a_mark", "parts_never_sent")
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
    central = Central(cluster)
    try:
        since = proven(cluster, central)
        # Green when the case ran to its end, whatever it found.
        result |= (kills if WHEN in ("agent", "central", "machine") else copies)(cluster, central, since) | {"ok": True}
    finally:
        (OUT / "central.log").write_bytes(inside(central.machine, "cat /fluent-bit.log"))
except (Failed, subprocess.SubprocessError) as error:
    result["error"] = str(error)
    log("FAILED", error)
finish(result)
