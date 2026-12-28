"""Gate 1: does a simple log sender repeat its unsent lines after its machine is copied?

One machine holds LINES unsent lines in memory and sends them FLUSH seconds after it wrote them.
It is copied COPIES times before that. A receiver on the same network stores whatever it is sent.
"""

import collections
import os
import time

from common import OUT, Cluster, Failed, file_there, finish, inside, log, show, until

COPIES = int(os.environ["COPIES"])
LINES, FLUSH = 50, 30
RECEIVER = "10.64.9.9"

result = {"gate": 1, "copies": COPIES, "lines_written": LINES, "flush_seconds": FLUSH, "ok": False}
try:
    cluster = Cluster()
    receiver = cluster.machine("receiver", "receiver 9000 /received", address=RECEIVER)
    until("the receiver", lambda: b"received" in inside(receiver, "ls /"))
    original = cluster.machine("original", f"sender {RECEIVER}:9000 {LINES} {FLUSH}")
    file_there(original, "/holding")
    log("the original holds", LINES, "unsent lines")

    copies = []
    if COPIES:
        point = cluster.capture(original)
        boot = cluster.ready(point)
        started = time.monotonic()
        for number in range(COPIES):
            copies.append(cluster.copy(point, boot, f"copy-{number + 1}"))
        # Nothing had been sent when the point was taken: no copy has the mark the sender leaves.
        for machine in copies:
            marks = inside(machine, "ls -d /sent /holding 2>/dev/null; true").decode().split()
            if marks != ["/holding"]:
                raise Failed(f"{machine} was not copied while the lines were unsent: {marks}")
        result["seconds_to_start_copies"] = round(time.monotonic() - started, 2)
        log(COPIES, "copies run, after", result["seconds_to_start_copies"], "s")

    for machine in [original, *copies]:
        file_there(machine, "/sent", seconds=90)
    received = inside(receiver, "cat /received").decode()
    (OUT / "received.tsv").write_text("from\treceived_ms\tline\n" + received)
    show(OUT / "received.tsv")

    rows = [line.split("\t") for line in received.splitlines()]
    counts = collections.Counter(line for _, _, line in rows)
    result |= {
        "lines_received": len(rows),
        "distinct_lines": len(counts),
        "repeated_lines": len(rows) - len(counts),
        "senders": len({sender for sender, _, _ in rows}),
        "times_each_line_arrived": sorted(set(counts.values())),
        "expected_if_every_copy_repeats": LINES * (COPIES + 1),
    }
    result["ok"] = len(counts) == LINES and len(rows) == LINES * (COPIES + 1)
except Failed as error:
    result["error"] = str(error)
    log("FAILED", error)
finish(result)
