"""One long story on real machines, with every hook off. It tests rescue, copies of copies, rollbacks and
lines in doubt in one store, and saves that store: the page in demo/ is made of it.

The app writes the lines of shop.txt. Every line that is stored is compared in full with that file.

  shop            writes 50 lines that it cannot send, is copied, and is removed
  web-1 to web-N  its copies: one of them delivers the 50 lines
  web-1-a         a copy of web-1
  web-2           goes on, and is rolled back with `forklore rollback`: web-2-back goes on instead
  web-3-a         a copy of web-3 that finds lines its agent had not read before the copy
  web-4           is rolled back by hand, and marked with `forklore undone`
"""

import base64
import collections
import gzip
import os
import pathlib
import sqlite3
import subprocess
import textwrap

from shared import (
    OUT, Cluster, Failed, agent, checked, collector, compare, events_of, finish, forklore, inside, lines, log,
    run, show, start, tree, truth, until, writer, written,
)
from common import ENV, WORK

COPIES = int(os.environ["COPIES"])
VX = ["--vx", str(WORK / "bin/vx")]
KEYS = {key: ENV[key] for key in ("VIRTAX_API", "VIRTAX_API_KEY")}
RUN = f"{os.environ['GITHUB_SERVER_URL']}/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{os.environ['GITHUB_RUN_ID']}"

SHOP = pathlib.Path(__file__).with_name("shop.txt")
#: Each text once: a line that is lost or repeated cannot hide behind another one.
TEXTS = SHOP.read_text().splitlines()
assert len(set(TEXTS)) == len(TEXTS)

result = {"when": "story", "source": "pipe", "hooks": "off", "copies": COPIES, "ok": False}
wrong, events = [], set()


def up_to(machine, line):
    # Put there whole: the app must not find the file empty.
    inside(machine, f"echo {line} > /until.part && mv /until.part /truth.until")
    until(f"line {line}", lambda: len([one for one in truth(machine) if one != ["done"]]) >= line)


def stored(machine, line):
    until(f"line {line} of {machine} in the store", lambda: len(lines(machine)) >= line, 60)


def expect(what, found, wanted):
    log(what, found)
    if found != wanted:
        wrong.append(f"{what}: {found}, not {wanted}")


def undone(machine):
    return next(one for one in tree() if one["id"] == machine)["undone"]


def removed(machine):
    """Remembers what it wrote before it is gone."""
    events.update(events_of({"": machine}, TEXTS))


try:
    cluster = Cluster()
    shop = start(cluster, "shop", f"TEXTS=/shop.txt {writer('pipe', len(TEXTS), 0)}", [])
    run("machine", "fs", "write", shop, "/shop.txt", "--input", str(SHOP))
    collector("STOP")
    inside(shop, "echo 50 > /truth.until; touch /start")
    until("the first lines", lambda: written(shop) >= 50)
    point = cluster.capture(shop)
    boot = cluster.ready(point)
    web = {number: cluster.copy(point, boot, f"web-{number}") for number in range(1, COPIES + 1)}
    removed(shop)
    cluster.remove(shop)
    collector("CONT")
    for machine in web.values():
        stored(machine, 50)
    kept = lines("--all")
    expect("lines in the store, of which the shop sent none:", len(kept), 50)
    expect("lines of the shop that a copy delivered:", next(one for one in tree() if one["id"] == shop)["rescued"], 50)

    for machine in web.values():
        up_to(machine, 60)
    one = web[1]
    point = cluster.capture(one)
    child = cluster.copy(point, cluster.ready(point), "web-1-a")
    up_to(one, 65)
    up_to(child, 70)

    # Rolled back with the command, which stops the machine: its last lines are still with it then.
    two = web[2]
    stored(two, 60)
    point = cluster.capture(two)
    cluster.ready(point)
    up_to(two, 75)
    removed(two)
    said = forklore("rollback", two, point, *VX, env=KEYS)
    log(said)
    back = next(one["id"] for one in tree() if one["name"] == "web-2-back")
    expect("undone lines of web-2:", undone(two), 15)
    up_to(back, 72)
    stored(back, 72)
    expect("undone lines in web-2-back's history:", sum(one["undone"] for one in lines(back)), 0)
    expect("lines in web-2's history:", len(lines(two)), 75)

    # The agent has read none of these when the machine is copied.
    three = web[3]
    stored(three, 60)
    agent(three, "STOP")
    up_to(three, 70)
    point = cluster.capture(three)
    doubting = cluster.copy(point, cluster.ready(point), "web-3-a")
    agent(three, "CONT")
    agent(doubting, "CONT")
    stored(three, 70)
    stored(doubting, 70)
    expect("uncertain lines of web-3-a:", sum(bool(one["uncertain"]) for one in lines(doubting)), 10)

    # Rolled back by hand, and Forklore is told.
    four = web[4]
    stored(four, 60)
    point = cluster.capture(four)
    boot = cluster.ready(point)
    up_to(four, 65)
    stored(four, 65)
    removed(four)
    run("machine", "stop", four, "--wait")
    again = cluster.copy(point, boot, "web-4-back")
    up_to(again, 68)
    stored(again, 68)
    expect("undone lines of web-4 before anyone said so:", undone(four), 0)
    forklore("undone", four, "--by", again)
    expect("undone lines of web-4:", undone(four), 5)
    forklore("undone", four, "--by", again, "--not")
    expect("undone lines of web-4 after the mark was taken back:", undone(four), 0)
    forklore("undone", four, "--by", again)
    try:
        forklore("undone", one, "--by", again)
        wrong.append("web-1 was marked as undone by a copy of web-4")
    except Failed as error:
        log("refused, as it should be:", error)

    stored(one, 65)
    stored(child, 70)
    parents = {one["id"]: one["parent"] for one in tree()}
    wanted = {machine: shop for machine in web.values()} | {child: one, back: two, doubting: three, again: four}
    expect("machines under the wrong one:", [name for name, of in wanted.items() if parents.get(name) != of], [])
    alive = {name: machine for name, machine in web.items() if machine not in (two, four)}
    alive |= {"web-1-a": child, "web-2-back": back, "web-3-a": doubting, "web-4-back": again}
    events |= events_of(alive, TEXTS)
    kept = lines("--all")
    counts, faults, _ = compare(events, kept)
    wrong += faults
    for name, machine in alive.items():
        history = [one["body"] for one in lines(machine)]
        if history != TEXTS[: len(history)]:
            wrong.append(f"{name}'s history has gaps or repeats: {collections.Counter(history).most_common(3)}")
    sound = checked()
    wrong += sound["wrong"][:10]
    result |= {
        "machines": len(tree()), **counts, "undone": sum(one["undone"] for one in tree()),
        "delivered_by_a_copy": sum(one["rescued"] for one in tree()),
        "proven_repeats_shown_once": sound["repeats"], "records": sound["records"], "wrong": wrong, "ok": not wrong,
    }

    # The store as one file, with a label that stays in it: whatever shows it says where it is from.
    subprocess.run(["sudo", os.environ["FORKLORE"], "check"], check=True)
    live = os.environ["STORE"] + "/store.db"
    subprocess.run(["sudo", "sqlite3", live, f".backup {OUT}/recorded.db"], check=True)
    subprocess.run(["sudo", "chown", str(os.getuid()), OUT / "recorded.db"], check=True)
    with sqlite3.connect(OUT / "recorded.db") as copy:
        copy.execute("PRAGMA journal_mode = DELETE")
        copy.execute("CREATE TABLE recorded (run TEXT NOT NULL, about TEXT NOT NULL)")
        version = (WORK / "logs/host.txt").read_text().split("\n")[0]
        about = f"A test app on {len(tree())} machines of {version}, on a GitHub runner, with every hook off."
        copy.execute("INSERT INTO recorded VALUES (?, ?)", (RUN, about))
    subprocess.run([os.environ["FORKLORE"], "page", "--store", OUT / "recorded.db", "--save", OUT / "page.html"], check=True)
    for name, text in (("tree.txt", forklore("tree")), ("web-2-back.txt", forklore("logs", back))):
        (OUT / name).write_text(text)
        show(OUT / name)
    packed = base64.b64encode(gzip.compress((OUT / "recorded.db").read_bytes(), mtime=0)).decode()
    (OUT / "recorded.db.gz.base64").write_text("\n".join(textwrap.wrap(packed, 200)))
    show(OUT / "recorded.db.gz.base64")
except (Failed, subprocess.SubprocessError, StopIteration) as error:
    result |= {"error": repr(error), "wrong": wrong}
    log("FAILED", repr(error))
    try:
        log(forklore("tree"))
    except Failed as other:
        log(other)
finish(result)
