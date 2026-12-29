"""What the drivers on real machines share: Forklore's own commands, the test app, and the count."""

import collections
import json
import os
import pathlib
import re
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2] / "gates/scripts"))
from common import OUT, Cluster, Failed, ask, finish, inside, log, run, show, until  # noqa: E402, F401

HOST, FILE = "10.64.255.250", "/var/log/app.log"
INSIDE = "/virtax/services/forklore/bin/forklore"


def forklore(*words, good=(0,), env=None):
    # sudo leaves the environment behind, so what the program needs of it is named.
    names = [f"--preserve-env={','.join(env)}"] if env else []
    done = subprocess.run(
        ["sudo", *names, os.environ["FORKLORE"], *words],
        capture_output=True, text=True, timeout=120, env={**os.environ, **(env or {})},
    )
    if done.returncode not in good:
        raise Failed(f"forklore {' '.join(words)}: exit {done.returncode}: {done.stderr} {done.stdout[:2000]}")
    return done.stdout


def lines(*words):
    found = [json.loads(line) for line in forklore("logs", *words, "--json").splitlines()]
    for one in found:
        # Some lines are padded. Nothing else is taken off, so every other byte has to be right.
        one["body"] = re.sub(r"^(line \d+) x+$", r"\1", one["body"])
    return found


def checked():
    return json.loads(forklore("check", "--json", good=(0, 1)))


def tree():
    return json.loads(forklore("tree", "--json"))["machines"]


def collector(signal):
    subprocess.run(["sudo", "pkill", f"-{signal}", "-f", "[f]orklore collector"], check=True)


def agent(machine, signal):
    """Sends a signal to a machine's agent, through the guest service that is there for it."""
    inside(machine, f"rm -f /run/held; echo {signal} > /run/hold")
    until(f"the agent to {signal}", lambda: inside(machine, "cat /run/held 2>/dev/null; true").split() == [signal.encode()])


def truth(machine):
    return [line.split() for line in inside(machine, "cat /truth").decode().splitlines()]


def written(machine):
    return int(inside(machine, "wc -l < /truth").decode())


def writer(source, count, pause):
    if source == "pipe":
        return f"{INSIDE} run -- /writer {count} {pause} /truth"
    return f"/writer {count} {pause} /truth {FILE}"


def start(cluster, name, what, files, more=()):
    """A machine whose app runs once, after /start is there. Answers once its agent was heard."""
    config = json.dumps({"collector": HOST, "files": files})
    script = (
        f"if [ ! -e /ended ]; then while [ ! -e /start ]; do sleep 0.05; done; touch /ended; {what}; "
        "echo $? > /ended; fi; exec sleep 1000000"
    )
    made = ask(
        "machine", "create", cluster.disk(cluster.image), "--name", name, "--memory", "256M",
        "--net", f"eth0={cluster.network}", "--service", "forklore", "--service", "hold",
        "--config", f"forklore={config}", "--command", "/bin/sh", "--command", "-c", "--command", script, *more, "--wait",
    )["id"]
    run("machine", "fs", "write", made, "/writer", "--input", os.environ["WRITER"], "--mode", "755")
    until("the agent", lambda: inside(made, "test -S /run/forklore.sock && echo yes"))
    until("the first hello", lambda: made in forklore("tree", good=(0, 1)))
    return made


def events_of(machines, texts=None):
    """What really happened: the distinct lines over all machines, each with the generation it was
    written in, or with two when the machine was copied while it was written. `texts` are the app's
    lines in order, when they are not `line N`."""
    events = set()
    for machine in machines.values():
        for number, *generations in (line for line in truth(machine) if line != ["done"]):
            body = texts[int(number) - 1] if texts else f"line {number}"
            events.add((body, tuple(sorted(set(generations)))))
    return events


def compare(events, kept):
    """Holds the lines that were kept against the events: the counts, what is wrong, and the marked."""
    certain = collections.Counter((one["body"], one["written_in"]) for one in kept if not one["uncertain"])
    doubtful = collections.Counter(one["body"] for one in kept if one["uncertain"])
    real = {(body, generation) for body, generations in events for generation in generations}
    false = [claim for claim in certain if claim not in real]
    short = collections.Counter(
        body for body, generations in events if not any((body, generation) in certain for generation in generations)
    )
    lost = [body for body, count in short.items() if count > doubtful[body]]
    repeated = sum(certain.values()) - len(certain) + len(false)
    wrong = []
    if lost:
        wrong.append(f"lost: {lost[:10]}")
    if repeated:
        wrong.append(f"repeated without a mark: {false[:10] or certain.most_common(5)}")
    counts = {
        "lines_written": len(events),
        "lines_stored": len(kept),
        "kept_twice_with_a_mark": len(kept) - len(events),
        "lost": len(lost),
        "repeated_without_a_mark": repeated,
        "uncertain": sum(doubtful.values()),
    }
    return counts, wrong, doubtful
