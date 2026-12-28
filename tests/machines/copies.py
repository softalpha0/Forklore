"""Forklore on real copied machines, held against what the test app really wrote.

  WHEN    unsent  the lines are in the agent's queue, and the collector is held still
          unread  the lines are in the pipe or the file, and the agent is held still
          busy    the app writes on while it is copied
          levels  a copy of a copy of a copy, and the original is removed before it sent anything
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
import json
import os
import pathlib
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2] / "gates/scripts"))
from common import OUT, Cluster, Failed, ask, finish, inside, log, run, show, until  # noqa: E402

WHEN, SOURCE, HOOKS = os.environ["WHEN"], os.environ["SOURCE"], os.environ["HOOKS"]
COPIES = int(os.environ["COPIES"])
HOST, FILE = "10.64.255.250", "/var/log/app.log"
INSIDE = "/virtax/services/forklore/bin/forklore"
BUSY = WHEN == "busy"
FIRST, LINES, PAUSE = (4000, 20000, 200) if BUSY else (50, 100, 0)


def forklore(*words, good=(0,)):
    done = subprocess.run(["sudo", os.environ["FORKLORE"], *words], capture_output=True, text=True, timeout=120)
    if done.returncode not in good:
        raise Failed(f"forklore {' '.join(words)}: exit {done.returncode}: {done.stderr} {done.stdout[:2000]}")
    return done.stdout


def lines(*words):
    return [json.loads(line) for line in forklore("logs", *words, "--json").splitlines()]


def collector(signal):
    subprocess.run(["sudo", "pkill", f"-{signal}", "-f", "[f]orklore collector"], check=True)


def agent(machine, signal):
    inside(machine, f"kill -{signal} $(pgrep -f '[f]orklore agent')")


def truth(machine):
    return [line.split() for line in inside(machine, "cat /truth").decode().splitlines()]


def written(machine):
    return int(inside(machine, "wc -l < /truth").decode())


def app(cluster):
    """The original: the app starts once the agent runs, and stops after FIRST lines unless it is busy."""
    what = f"{INSIDE} run -- /writer {LINES} {PAUSE} /truth" if SOURCE == "pipe" else f"/writer {LINES} {PAUSE} /truth {FILE}"
    config = json.dumps({"collector": HOST, "files": [FILE] if SOURCE == "file" else []})
    made = ask(
        "machine", "create", cluster.disk(cluster.image), "--name", "original", "--memory", "256M",
        "--net", f"eth0={cluster.network}", "--service", "forklore", "--config", f"forklore={config}",
        "--command", "/bin/sh", "--command", "-c", "--command",
        f"while [ ! -e /start ]; do sleep 0.05; done; {what}; echo $? > /ended; exec sleep 1000000", "--wait",
    )["id"]
    run("machine", "fs", "write", made, "/writer", "--input", os.environ["WRITER"], "--mode", "755")
    until("the agent", lambda: inside(made, "test -S /run/forklore.sock && echo yes"))
    until("the first hello", lambda: made in forklore("tree", good=(0, 1)))
    return made


result = {"when": WHEN, "source": SOURCE, "copies": COPIES, "hooks": HOOKS, "ok": False}
wrong = []
try:
    cluster = Cluster()
    original = app(cluster)
    machines, parents = {"original": original}, {}
    if WHEN in ("unsent", "levels"):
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

    if WHEN == "levels":
        above = "original"
        for level in range(1, COPIES + 1):
            name = f"level-{level}"
            point = cluster.capture(machines[above])
            machines[name] = cluster.copy(point, cluster.ready(point), name)
            parents[machines[name]] = machines[above]
            above = name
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
    if WHEN == "unread":
        for machine in machines.values():
            agent(machine, "CONT")
    if WHEN in ("unsent", "levels"):
        collector("CONT")
    for machine in machines.values():
        inside(machine, "rm -f /truth.until")
    for name, machine in machines.items():
        until(f"the end of {name}'s app", lambda: truth(machine)[-1] == ["done"], 180, 1)
        if SOURCE == "pipe":
            until(f"the end of {name}'s runner", lambda: inside(machine, "cat /ended").strip() == b"0", 60, 1)
        until(f"all lines of {name}", lambda: len(lines(machine)) >= LINES, 120, 1)

    events, straddling = set(), set()
    for name, machine in machines.items():
        for number, before, after in truth(machine)[:-1]:
            (events if before == after else straddling).add((f"line {number}", before if before == after else (before, after)))
        # A machine's own history: every line it lived through, once, in order.
        history = [one["body"] for one in lines(machine)]
        if history != [f"line {n}" for n in range(1, LINES + 1)]:
            counted = collections.Counter(history)
            wrong.append(f"{name}'s history is not lines 1 to {LINES}: {len(history)} lines, {len(counted)} distinct")

    kept = lines("--all")
    certain = collections.Counter((one["body"], one["written_in"]) for one in kept if not one["uncertain"])
    # A line written while its machine was copied may be on either side.
    either = {(body, generation) for body, pair in straddling for generation in pair}
    false = [claim for claim in certain if claim not in events and claim not in either]
    doubtful = collections.Counter(one["body"] for one in kept if one["uncertain"])
    lost = []
    short = collections.Counter(body for body, generation in events if (body, generation) not in certain)
    for body, count in short.items():
        if count > doubtful[body]:
            lost.append(body)
    checked = json.loads(forklore("check", "--json", good=(0, 1)))
    tree = json.loads(forklore("tree", "--json"))
    if not checked["ok"]:
        wrong += checked["wrong"][:10]
    drawn = {one["id"]: one["parent"] for one in tree["machines"]}
    for machine, parent in parents.items():
        if drawn.get(machine) != parent:
            wrong.append(f"the tree has {machine} under {drawn.get(machine)}, not {parent}")
    repeated = sum(certain.values()) - len(certain) + len(false)
    if lost:
        wrong.append(f"lost: {lost[:10]}")
    if repeated:
        wrong.append(f"repeated without a mark: {false[:10] or certain.most_common(5)}")
    rescued = sum(one["rescued"] for one in tree["machines"])
    if WHEN == "levels" and rescued < FIRST:
        wrong.append(f"only {rescued} of the original's {FIRST} lines were delivered by a copy")
    result |= {
        "machines": len(machines),
        "lines_written": len(events) + len(straddling),
        "lines_stored": len(kept),
        "lost": len(lost),
        "repeated_without_a_mark": repeated,
        "uncertain": sum(doubtful.values()),
        "proven_repeats_shown_once": checked["repeats"],
        "delivered_by_a_copy": rescued,
        "records": checked["records"],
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
    if not BUSY:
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
