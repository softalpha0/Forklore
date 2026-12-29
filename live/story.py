#!/usr/bin/env python3
"""Plays one small story on this server's virtax, and saves what Forklore has of it as one page.

  shop        writes the log of a small shop while the collector is held still, as in an outage. It is
              copied, and removed before it could send anything
  web-1 to 3  its copies: one of them delivers the shop's lines, and each goes on with orders of its own
  web-2       gets a bad release, and is rolled back: web-2-back goes on instead

Before each story everything of the one before is removed: its machines, points and disks, and the
store. So the disk holds one story at a time, and the page is always the last one that went well.

Runs as root, from forklore-story.timer. Its settings are in /etc/forklore/live.env.
"""

import json
import os
import pathlib
import random
import shutil
import sqlite3
import subprocess
import sys
import time

STORE = pathlib.Path("/var/lib/forklore/store.db")
PAGE = pathlib.Path(os.environ.get("PAGE", "/var/www/forklore/index.html"))
EVERY = os.environ.get("EVERY", "15 minutes")
HOST = "10.64.255.250"
NETWORK, IMAGE = "forklore-live", "forklore-live-image"
IMAGES = [
    "mirror.gcr.io/library/alpine:3.20",
    "docker.io/library/alpine:3.20",
    "public.ecr.aws/docker/library/alpine:3.20",
]
#: A story is not begun with less free than this. virtax itself lets writes wait below 20 GiB.
FREE = 22 << 30
#: The shop's app: it writes the lines it is given, one after another, and then waits for more.
APP = (
    "while :; do if [ -e /lines ]; then mv /lines /now; while read -r line; do echo \"$line\"; sleep 0.0$((RANDOM % 9)); "
    "done < /now; touch /said; else sleep 0.05; fi; done"
)


class Failed(Exception):
    pass


def log(*words):
    print(*words, flush=True)


def command(*words, timeout=120):
    words = list(map(str, words))
    try:
        done = subprocess.run(words, capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired as error:
        raise Failed(f"{' '.join(words)}: no answer in {timeout} s") from error
    if done.returncode:
        raise Failed(f"{' '.join(words)}: exit {done.returncode}: {done.stderr.strip()[:1000]}")
    return done.stdout


def vx(*words):
    return command("vx", *words)


def ask(*words):
    return json.loads(vx(*words, "--json"))


def listed(*words):
    """The things of such a list, whatever the list is called in the answer."""
    found = ask(*words)
    return found if isinstance(found, list) else next(value for value in found.values() if isinstance(value, list))


def inside(machine, script):
    return vx("machine", "exec", "--no-terminal", machine, "--", "sh", "-c", script)


def forklore(*words):
    return command("forklore", *words)


def until(what, check, seconds=60):
    end, last = time.monotonic() + seconds, None
    while time.monotonic() < end:
        try:
            if got := check():
                return got
        except Failed as error:
            last = error
        time.sleep(0.3)
    raise Failed(f"{what}: not in {seconds} s ({last})")


def collector(signal):
    subprocess.run(["pkill", f"-{signal}", "-f", "[f]orklore collector"], check=True)


# What is there of the story before

def clean():
    """Removes what a story made, and nothing else: all of it is on the story's own network, or named so."""
    networks = [one["id"] for one in listed("network", "list") if one.get("name") == NETWORK]
    gone = []
    for network in networks:
        gone += [one["id"] for one in listed("machine", "list", "--network", network)]
    points = [point["id"] for machine in gone for point in listed("point", "list", "--machine", machine)]
    points += [one["id"] for one in listed("point", "list") if one.get("name") == NETWORK and one["id"] not in points]
    for machine in gone:
        try:
            vx("machine", "stop", machine, "--force", "--wait")
        except Failed as error:
            log("not stopped, and removed all the same:", error)
        vx("machine", "remove", machine, "--disks", "all")
    for point in points:
        vx("point", "remove", point)
    for one in listed("disk", "list", "--unused"):
        if one.get("name") == NETWORK:
            vx("disk", "remove", one["id"])
    log(f"removed {len(gone)} machines and {len(points)} points of the story before")


def new_store():
    """The collector makes a new store when it is started without one."""
    for path in STORE.parent.glob(STORE.name + "*"):
        path.unlink()
    collector("KILL")
    until("the collector", lambda: STORE.exists() and subprocess.run(
        ["pgrep", "-f", "[f]orklore collector"], capture_output=True).returncode == 0)


def ready():
    """The network and the image's disk. Both stay from story to story."""
    network = next((one["id"] for one in listed("network", "list") if one.get("name") == NETWORK), None)
    network = network or ask("network", "create", "--name", NETWORK)["id"]
    image = next((one["id"] for one in listed("disk", "list") if one.get("name") == IMAGE), None)
    if image:
        vx("disk", "wait", image)
        return network, image
    for name in IMAGES:
        image = ask("disk", "from-image", name, "--name", IMAGE)["id"]
        try:
            vx("disk", "wait", image)
            return network, image
        except Failed as error:
            log(f"{name}:", error)
            vx("disk", "remove", image)
    raise Failed("no registry gave the image")


# The shop

class Orders:
    """Orders with numbers that go up from story to story, for as long as the clock does."""

    def __init__(self):
        self.next = int(time.time() - 1_798_000_000) // 10

    def lines(self, many):
        cities = ["Lagos", "Turin", "Leeds", "Porto", "Lyon", "Accra", "Gdansk", "Bergen"]
        every = []
        while len(every) < many:
            number, items = self.next, random.randint(1, 6)
            self.next += 1
            every.append(f"order {number} placed: {items} items, {random.randint(900, 24000) / 100:.2f} EUR")
            if random.random() < 0.12:
                every.append(f"payment for order {number} declined: card expired")
                continue
            every.append(f"order {number} paid by {random.choice(['card', 'card', 'invoice', 'bank transfer'])}")
            every.append(f"order {number} packed, {random.randint(3, 90) / 10} kg")
            every.append(f"order {number} shipped to {random.choice(cities)}")
        return every[:many]


def says(machine, lines):
    """Has the machine's app write these lines, and answers once it has."""
    text = "\n".join(lines).replace("'", "")
    inside(machine, f"rm -f /said; echo '{text}' > /lines.part && mv /lines.part /lines")
    until(f"the lines of {machine}", lambda: "yes" in inside(machine, "[ -e /said ] && echo yes || echo no"))


def disk_of(disk):
    copy = ask("disk", "copy", disk, "--name", NETWORK)["id"]
    vx("disk", "wait", copy)
    return copy


def copies(machine, network, names):
    point = ask("machine", "capture", machine, "--name", NETWORK)["id"]
    vx("point", "wait", point)
    boot = next(disk["disk"] for disk in ask("point", "get", point)["disks"] if disk["name"] == "boot")
    made = [
        ask("machine", "create", disk_of(boot), "--point", point, "--name", name, "--net", f"eth0={network}", "--wait")["id"]
        for name in names
    ]
    return point, made


def has(machine, many):
    return lambda: len(forklore("logs", machine, "--json").splitlines()) >= many


def tell(network, image):
    orders = Orders()
    shop = ask(
        "machine", "create", disk_of(image), "--name", "shop", "--memory", "128M", "--net", f"eth0={network}",
        # The machines reach the collector, and nothing outside this server.
        "--egress", "eth0=none", "--service", "forklore", "--config", "forklore=" + json.dumps({"collector": HOST, "files": []}),
        "--command", "/bin/sh", "--command", "-c", "--command",
        f"exec /virtax/services/forklore/bin/forklore run -- sh -c '{APP}'", "--wait",
    )["id"]
    until("the shop's agent", lambda: "yes" in inside(shop, "[ -S /run/forklore.sock ] && echo yes || echo no"))
    until("the shop's first word", lambda: shop in forklore("tree"))
    collector("STOP")
    try:
        says(shop, orders.lines(24))
        _, web = copies(shop, network, ["web-1", "web-2", "web-3"])
        vx("machine", "stop", shop, "--force", "--wait")
        vx("machine", "remove", shop, "--disks", "all")
    finally:
        collector("CONT")
    for machine in web:
        until("the shop's lines, from a copy", has(machine, 24))
    own = [random.randint(9, 15) for _ in web]
    for machine, many in zip(web, own):
        says(machine, orders.lines(many))

    two = web[1]
    until("the lines of web-2", has(two, 24 + own[1]))
    point = ask("machine", "capture", two, "--name", NETWORK)["id"]
    vx("point", "wait", point)
    number = orders.next
    says(two, ["release 2.4 started"] + [
        line for at in range(4) for line in (f"order {number + at} placed: 1 items, 0.00 EUR", f"order {number + at} failed: price is missing")
    ] + ["too many failed orders: release 2.4 is taken back"])
    log(forklore("rollback", two, point, "--vx", shutil.which("vx")))
    back = next(one["id"] for one in json.loads(forklore("tree", "--json"))["machines"] if one["name"] == "web-2-back")
    says(back, ["release 2.3 goes on"] + orders.lines(10))
    says(web[0], orders.lines(6))
    until("the last lines of web-2-back", has(back, 24 + own[1] + 11))
    until("the last lines of web-1", has(web[0], 24 + own[0] + 6))
    until("the last lines of web-3", has(web[2], 24 + own[2]))


def publish():
    """The page of the store as it is now, with when it was made."""
    checked = json.loads(forklore("check", "--json"))
    if not checked["ok"]:
        raise Failed(f"forklore check: {checked['wrong'][:5]}")
    half = PAGE.parent.parent / "forklore-store.db"
    half.unlink(missing_ok=True)
    source, copy = sqlite3.connect(STORE), sqlite3.connect(half)
    with copy:
        source.backup(copy)
    copy.execute("PRAGMA journal_mode = DELETE")
    machines = copy.execute("SELECT count(*) FROM machines").fetchone()[0]
    with copy:
        copy.execute("CREATE TABLE recorded (run TEXT NOT NULL, about TEXT NOT NULL)")
        when = time.strftime("%d %B %Y, %H:%M UTC", time.gmtime())
        copy.execute("INSERT INTO recorded VALUES ('', ?)", (
            f"{machines} virtax machines on this server wrote it until {when}. A new story is played every {EVERY}: load the page again.",
        ))
    copy.close()
    source.close()
    forklore("page", "--store", half, "--save", PAGE)
    PAGE.chmod(0o644)
    half.unlink()
    log(f"{checked['lines']} lines of {machines} machines are on the page")


def main():
    started = time.monotonic()
    free = shutil.disk_usage("/").free
    clean()
    if free < FREE:
        raise Failed(f"only {free >> 30} GiB are free on the server: no story is played")
    new_store()
    tell(*ready())
    publish()
    log(f"the story took {time.monotonic() - started:.0f} s, and {shutil.disk_usage('/').free >> 30} GiB are free")


if __name__ == "__main__":
    try:
        main()
    except (Failed, subprocess.SubprocessError, OSError, StopIteration) as error:
        # The page stays the one of the last story that went well.
        log("FAILED", repr(error))
        sys.exit(1)
