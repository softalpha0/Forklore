"""Gate 2: how often do a copy's first new records repeat the original's nonce?

No guest service is given to any machine, so there are no hooks at all. Each round makes a fresh
original that writes records without pause, takes a point while it writes, and starts copies of it.
"""

import os
import time

import analyse
from common import OUT, Cluster, Failed, file_there, finish, inside, log, show

ROUNDS, COPIES, CPUS = (int(os.environ[name]) for name in ("ROUNDS", "COPIES", "CPUS"))
#: How many of the copies' first new records the original's dump must reach past.
REACH = 250_000

raw = OUT / "raw"
raw.mkdir(exist_ok=True)
result = {"gate": 2, "rounds": ROUNDS, "copies_per_round": COPIES, "cpus": CPUS, "ok": False, "errors": []}
rows = []
try:
    cluster = Cluster()
    for number in range(1, ROUNDS + 1):
        original = None
        try:
            original = cluster.machine(f"original-{number}", "nonce", "--cpus", CPUS)
            file_there(original, "/ready")
            time.sleep(2 + number * 0.37)
            point = cluster.capture(original)
            time.sleep(2)  # the original writes on, well past what any copy will write
            inside(original, "touch /stop")
            oldest, newest = map(int, file_there(original, "/stopped").split()[:2])
            boot = cluster.ready(point)

            dumps = {}
            for one in range(1, COPIES + 1):
                name, machine = f"r{number:02}-c{one:02}", None
                try:
                    machine = cluster.copy(point, boot, name)
                    dumps[name] = analyse.Dump(cluster.saved(machine, "/out"))
                except Failed as error:
                    result["errors"].append(f"{name}: {error}")
                    log("FAILED", name, error)
                finally:
                    if machine:
                        cluster.remove(machine)
            if not dumps:
                continue
            first = min(dump.start for dump in dumps.values())
            last = max(dump.changed for dump in dumps.values()) + REACH
            inside(original, f"echo {first} {last} > /want")
            kept = analyse.Dump(cluster.saved(original, "/out"))
            log(f"round {number}: {len(dumps)} copies; the original has {oldest}..{newest}, compared {kept.start}..{kept.end}")
            found = analyse.compare(kept, dumps, number)
            rows += found
            analyse.keep(raw / f"round-{number:02}.csv.gz", kept, dumps)
        except Failed as error:
            result["errors"].append(f"round {number}: {error}")
            log("FAILED round", number, error)
        finally:
            if original:
                cluster.remove(original)
    analyse.table(OUT / "copies.csv", rows)
    show(OUT / "copies.csv")
    result |= analyse.summary(rows)
    # The job is green when every copy was measured. What the numbers mean for the gate is not decided here.
    result["ok"] = len(rows) == ROUNDS * COPIES
except Failed as error:
    result["errors"].append(str(error))
    log("FAILED", error)
finish(result)
