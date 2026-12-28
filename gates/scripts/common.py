"""What the gate drivers share: virtax through its own command line, vx, and a place for raw results."""

import json
import os
import pathlib
import subprocess
import time

WORK = pathlib.Path(os.environ["WORK"])
OUT = pathlib.Path(os.environ["OUT"])
GATE = pathlib.Path(os.environ["GATE"])
IMAGE = "public.ecr.aws/docker/library/alpine:3.20"
ADDRESS = next(
    line.split()[1] for line in (WORK / "logs/host.txt").read_text().splitlines() if line.startswith("address ")
)
ENV = {
    **os.environ,
    "VIRTAX_API": ADDRESS,
    "VIRTAX_API_KEY": (WORK / ".virtax-state/api-key").read_text().strip(),
}
OUT.mkdir(parents=True, exist_ok=True)


class Failed(Exception):
    pass


def log(*words):
    line = f"[{time.strftime('%H:%M:%S', time.gmtime())}] " + " ".join(str(word) for word in words)
    print(line, flush=True)
    with open(OUT / "driver.log", "a") as file:
        file.write(line + "\n")


def run(*words, stdin=None, timeout=180):
    try:
        done = subprocess.run(
            [str(WORK / "bin/vx"), *map(str, words)], env=ENV, input=stdin, capture_output=True, timeout=timeout
        )
    except subprocess.TimeoutExpired as error:
        raise Failed(f"vx {' '.join(map(str, words))}: no answer in {timeout} s") from error
    if done.returncode:
        raise Failed(
            f"vx {' '.join(map(str, words))}: exit {done.returncode}: "
            f"{done.stderr.decode(errors='replace').strip()} {done.stdout.decode(errors='replace').strip()}"[:2000]
        )
    return done.stdout


def ask(*words, **more):
    """A vx command with --json, before any `--`."""
    words = list(map(str, words))
    at = words.index("--") if "--" in words else len(words)
    return json.loads(run(*words[:at], "--json", *words[at:], **more))


def inside(machine, script, timeout=60):
    return run("machine", "exec", "--no-terminal", machine, "--", "sh", "-c", script, timeout=timeout)


def until(what, check, seconds=60, every=0.2):
    end = time.monotonic() + seconds
    last = None
    while time.monotonic() < end:
        try:
            got = check()
            if got:
                return got
        except Failed as error:
            last = error
        time.sleep(every)
    raise Failed(f"{what}: not in {seconds} s ({last})")


def file_there(machine, path, seconds=60):
    """The text of a small file, once it is there and not empty."""
    return until(f"{path} in {machine}", lambda: inside(machine, f"test -f {path} && cat {path}"), seconds)


class Cluster:
    """Makes machines, and remembers them to take them away."""

    def __init__(self):
        self.network = ask("network", "create", "--name", "gate")["id"]
        self.image = ask("disk", "from-image", IMAGE, "--name", "alpine")["id"]
        self.image_ready()

    def image_ready(self):
        """Waits for the public image to become a disk. Some runs have stalled here: say what virtax knew then."""
        started = time.monotonic()
        for _ in range(5):
            try:
                run("disk", "wait", self.image, timeout=60)
                log(f"the image is a disk after {time.monotonic() - started:.1f} s")
                return
            except Failed as error:
                log("STALLED", error)
                log("the disk now:", json.dumps(ask("disk", "get", self.image)))
                worker = subprocess.run(
                    ["sudo", "journalctl", "-u", "virtax-worker", "-u", "virtax-storage", "-u", "virtax-control",
                     "--no-pager", "-o", "short-precise", "-n", "60"],
                    capture_output=True, text=True,
                ).stdout
                log("the nodes' logs:\n" + worker)
        raise Failed("the public image never became a disk")

    def disk(self, of):
        disk = ask("disk", "copy", of)["id"]
        run("disk", "wait", disk)
        return disk

    def machine(self, name, command, *flags, memory="256M", address=None):
        """A machine whose command is the gate program, started once it has been put there."""
        net = f"eth0={self.network}" + (f":{address}" if address else "")
        script = f"while [ ! -x /gate ]; do sleep 0.1; done; exec /gate {command}"
        made = ask(
            "machine", "create", self.disk(self.image), "--name", name, "--memory", memory, "--net", net,
            "--command", "/bin/sh", "--command", "-c", "--command", script, *flags, "--wait",
        )["id"]
        run("machine", "fs", "write", made, "/gate.part", "--input", GATE, "--mode", "755")
        inside(made, "chmod 755 /gate.part && mv /gate.part /gate")
        return made

    def saved(self, machine, path, seconds=60):
        """A file the gate program saves whole, by a rename, once it is there."""
        until(f"{path} in {machine}", lambda: inside(machine, f"test -f {path} && echo yes"), seconds)
        return run("machine", "fs", "read", machine, path)

    def capture(self, machine):
        """Takes a point. It answers once the machine was held still, before the point is ready."""
        return ask("machine", "capture", machine)["id"]

    def ready(self, point):
        run("point", "wait", point)
        boot = [disk["disk"] for disk in ask("point", "get", point)["disks"] if disk["name"] == "boot"]
        return boot[0]

    def copy(self, point, boot, name):
        return ask(
            "machine", "create", self.disk(boot), "--point", point, "--name", name,
            "--net", f"eth0={self.network}", "--wait",
        )["id"]

    def remove(self, *machines):
        for machine in machines:
            try:
                run("machine", "stop", machine, "--force", "--wait")
                run("machine", "remove", machine, "--disks", "boot")
            except Failed as error:
                log("not removed:", error)


def show(path):
    """Prints a result file into the job's log, between two marks, so that it can be read there too."""
    print(f"----- begin {path.name}", path.read_text().rstrip("\n"), f"----- end {path.name}", sep="\n", flush=True)


def finish(result):
    """Saves the result and ends the job: green only when the gate's own check held."""
    (OUT / "result.json").write_text(json.dumps(result, indent=2) + "\n")
    show(OUT / "result.json")
    log("RESULT", json.dumps({key: value for key, value in result.items() if not isinstance(value, list)}))
    raise SystemExit(0 if result.get("ok") else 1)
