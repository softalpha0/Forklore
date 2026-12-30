# The live demo

A server that plays a small story on real virtax machines every 15 minutes, and shows the last one on a public page. The page can only be read: it is one file, with no command, key or program behind it.

Each story: a shop's machine writes its log while the collector is held still. It is copied three times and removed, and a copy delivers its lines. One of the copies gets a bad release and is rolled back.

## What it needs

A spare server with x86-64, nested virtualization, a kernel that loads modules, 2 processors, 8 GB of memory, 60 GB of disk and Ubuntu 24.04 or newer. **virtax has no uninstall command**, so nothing else should be on it. The page is plain HTTP on port 8000, and that is the only port to lead outside. Port 7400, virtax's API, must never be.

## On boxd

[`boxd.sh`](boxd.sh) does it from a computer where the [boxd CLI](https://docs.boxd.sh/cli/installation) is signed in. It makes one isolated machine called `forklore` and nothing else. No sign-in is put on it, and boxd adds HTTPS in front of the page.

| Command | What it does |
|---|---|
| `live/boxd.sh create` | Makes the machine, leads its address to port 8000, and reboots it cold if its kernel loads no modules. If it was broken off, run it again |
| `live/boxd.sh check` | Installs virtax and copies one machine. It ends with PASSED or FAILED |
| `live/boxd.sh install` | Installs the demo, plays the first story, and looks at the page from outside |
| `live/boxd.sh cost` | Says what an hour of the demo costs. It takes about an hour and a half |
| `live/boxd.sh sleep` | Stops the machine until `wake`. If it were hibernated, a visit would wake it |
| `live/boxd.sh wake` | Starts it again, and sets the demo up on it once more |

After 4 hours without a visitor boxd hibernates the machine by itself. No stories are played then, and the next visitor wakes it.

## On another server

As a user who may use `sudo` without a password:

```bash
git clone https://github.com/softalpha0/Forklore.git && cd Forklore
```

First see whether virtax installs, and whether one machine copies:

```bash
live/check.sh
```

Then the demo:

```bash
live/install.sh
```

For another port than 8000, put `PORT=...` before it.

## Look after it

| Command | What it says |
|---|---|
| `systemctl list-timers forklore-story` | When the next story is played |
| `sudo journalctl -u forklore-story -n 20` | How the last ones went |
| `sudo forklore tree` | The store as it is now |

- Every story first removes the machines, points, disks and store of the one before.
- A story that fails leaves the page as it was, and the next one starts afresh.
- With less than 22 GiB free, none is played.
- To stop: `sudo systemctl disable --now forklore-story.timer`.

## What is different from a normal cluster

- There is no ingress node: the page needs none.
- virtax's installer reaches the server over SSH, from the server itself. Where nothing answers on port 22, as on a new machine of boxd, `virtax.sh` turns `ssh` on, and stops if it still does not answer.
- virtax gives its machines addresses from `10.64.0.0/11`, not from its usual `10.64.0.0/10`. A server on boxd can have an address of its own in the other half, such as `10.122.103.241`, and virtax then refuses the usual block. Where the server's own address, a route, a gateway or a DNS server is in `10.64.0.0/11` too, [`virtax.sh`](virtax.sh) stops before it installs anything, and says which.
- virtax takes a single server to another release only while no machine runs on it. `virtax.sh` stops the demo's machines for that, and the next story makes new ones. It leaves other machines alone: if one runs, nothing is upgraded. The [Upgrade](../.github/workflows/upgrade.yml) workflow tests this, from 0.1.25 to 0.1.27 in [run 52675931435](https://github.com/softalpha0/Forklore/actions/runs/52675931435).
- The web server takes port 8000 of the server's own address only.
- virtax's API and console and the registry (ports 7400, 7480 and 5001) are closed to the server's network card, whatever is set in front of it.
- The machines cannot reach the internet, and nobody on the internet can reach them.
- The hooks are on, as the README advises.

[`test.sh`](test.sh) holds a server to all of this, and [`outside.sh`](outside.sh) looks at it as anyone on the internet can. The [Live server](../.github/workflows/live.yml) workflow runs both on a fresh runner cut to 2 processors and 8 GB, with SSH off as on boxd.

On boxd, `check.sh` passed in 65 seconds on 29 December 2026, and the page is live at [forklore.nyc.boxd.sh](https://forklore.nyc.boxd.sh). It is not always on: the machine is put to sleep when it is not needed.
