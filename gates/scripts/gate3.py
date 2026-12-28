"""Gate 3: do a guest service and a host service run, and can the host service pull by machine id?

Each machine is given its own random token through the control API. Whoever pulls from a machine id
must get that machine's token back, so a copy mistaken for the original would show.
"""

import json
import os
import secrets

from common import OUT, Cluster, Failed, ask, finish, inside, log, run, show, until

COPIES = int(os.environ["COPIES"])
HOST = "10.64.255.250"

result = {"gate": 3, "copies": COPIES, "ok": False}
checks = []


def check(what, good, seen=None):
    checks.append({"check": what, "ok": bool(good), "seen": seen})
    log("ok  " if good else "FAIL", what, "" if good else seen)


def get(machine, path):
    """One request to the host service, from inside a machine."""
    return json.loads(inside(machine, f"wget -T 10 -qO- 'http://{HOST}{path}'"))


try:
    (OUT / "guest-services.json").write_bytes(run("guest-service", "list", "--json"))
    (OUT / "host-services.json").write_bytes(run("host-service", "list", "--json"))
    cluster = Cluster()
    flags = ("--service", "gate-guest", "--config", f'gate-guest={{"host":"{HOST}:80"}}')
    original = cluster.machine("original", "receiver 9000 /unused", *flags)
    until("the first pull", lambda: "pulled" in get(original, f"/pull?id={original}"), 90)
    point = cluster.capture(original)
    boot = cluster.ready(point)
    machines = {"original": original}
    for number in range(COPIES):
        machines[f"copy-{number + 1}"] = cluster.copy(point, boot, f"copy-{number + 1}")
    tokens, generations = {}, {}
    for name, machine in machines.items():
        tokens[name] = secrets.token_hex(8)
        inside(machine, f"echo {tokens[name]} > /token")
    check("every machine has an id of its own", len(set(machines.values())) == COPIES + 1, machines)

    for name, machine in machines.items():
        said = until(f"hello from {name}", lambda: get(machine, "/hello"))
        check(f"{name}: the host service knows who calls", said.get("machine") == machine, said)
        pulled = said.get("pulled", {})
        check(f"{name}: the pull from the caller's id reaches it", pulled.get("token") == tokens[name], said)
        check(f"{name}: no hook was told", pulled.get("hooks_told") == [], pulled.get("hooks_told"))
        check(
            f"{name}: it holds the original's lines",
            pulled.get("held") == [f"line {n} written by {original}" for n in range(1, 6)],
            pulled.get("held"),
        )
        check(f"{name}: it was told its own id", (pulled.get("configured") or [None])[-1] == machine, pulled)
        generations[name] = pulled.get("generation_id")
        # Asked for by id alone, from another machine: the caller's address plays no part.
        other = original if machine != original else list(machines.values())[-1]
        by_id = get(other, f"/pull?id={machine}")
        check(f"{name}: a pull by its id alone reaches it", by_id.get("pulled", {}).get("token") == tokens[name], by_id)

    unknown = get(original, "/pull?id=mch_00000000000000000000")
    check("a pull from an id that does not exist fails", "error" in unknown, unknown)
    gone = machines.popitem()[1]
    cluster.remove(gone)
    after = get(original, f"/pull?id={gone}")
    check("a pull from a removed machine fails", "error" in after, after)
    (OUT / "hellos.json").write_text(json.dumps(get(original, "/seen"), indent=1) + "\n")
    show(OUT / "hellos.json")
    # Not part of the gate: whether a guest service can read the id that told gate 2's copies apart.
    result["generation_ids_read_by_guest_services"] = generations
    result["generation_ids_all_differ"] = len(set(generations.values())) == len(machines) + 1 and not any(
        str(one).startswith("unread") for one in generations.values()
    )
    result["ok"] = all(one["ok"] for one in checks)
except Failed as error:
    result["error"] = str(error)
    log("FAILED", error)
result |= {"checks_passed": sum(one["ok"] for one in checks), "checks_made": len(checks), "checks": checks}
finish(result)
