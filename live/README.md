# The live demo

A server that plays a small story on real virtax machines every few minutes, and shows the last one on a public page. The page can only be read: it is one file, with no command, key or program behind it.

Each story: a shop's machine writes its log while the collector is held still. It is copied three times and removed, and a copy delivers its lines. One of the copies gets a bad release and is rolled back.

## What it needs

A spare server with x86-64, nested virtualization, 4 processors, 16 GB of memory, 100 GB of disk and Ubuntu 26.04. **virtax has no uninstall command**, so nothing else should be on it. Only ports 22, 80 and 443 may be open to the internet. Port 7400, virtax's API, must not be.

## Install it

On the server, as a user who may use `sudo` without a password:

```bash
git clone https://github.com/softalpha0/Forklore.git && cd Forklore
```

```bash
live/install.sh
```

It ends with the page's address. On Google Cloud that is `ADDRESS.sslip.io`, a public service that leads such names to the address in them. For a name of your own, let it lead to the server first, then:

```bash
SITE=forklore.example.com live/install.sh
```

## Look after it

| Command | What it says |
|---|---|
| `systemctl list-timers forklore-story` | When the next story is played |
| `sudo journalctl -u forklore-story -n 20` | How the last ones went |
| `sudo forklore tree` | The store as it is now |

- Every story first removes the machines, points, disks and store of the one before.
- A story that fails leaves the page as it was, and the next one starts afresh.
- With less than 10 GiB free, none is played.
- To stop: `sudo systemctl disable --now forklore-story.timer`.

## What is different from a normal cluster

- There is no ingress node. It would take ports 80 and 443 of the server's address, and here the page has them.
- The web server takes these ports of the server's own address only. The collector has port 80 too, at an address inside virtax, and a web server that asks for every address does not start.
- The machines cannot reach the internet, and nobody on the internet can reach them.
- The hooks are on, as the README advises.

[`test.sh`](test.sh) holds a server to all of this. The [Live server](../.github/workflows/live.yml) workflow runs it on a fresh runner. In [the last run](https://github.com/softalpha0/Forklore/actions/runs/52431038555) the same number of machines, points and disks was left after each of three stories.
