# Forklore

**One true log history for [virtax](https://github.com/boxd-sh/virtax) machines, even when they are copied.**

[![CI](https://github.com/softalpha0/Forklore/actions/workflows/ci.yml/badge.svg)](https://github.com/softalpha0/Forklore/actions/workflows/ci.yml)

**Status:** everything below works on real copied, rolled-back and killed machines, on one server.

**[Open the demo](https://softalpha0.github.io/Forklore/)** · **[Watch the 2-minute video](https://youtu.be/LF_gD6LkpQg)**

The demo has data recorded from a real run. It is one page to read, and nothing to install.

**[Open the live one](https://forklore.nyc.boxd.sh)**: a new story every 15 minutes, on real virtax machines. It is not always on. How it is made is in [`live/`](live/README.md).

## Results in 30 seconds

| On real virtax machines | Fluent Bit | Forklore |
|---|---|---|
| 20 copies of a machine with 50 unsent lines | [1,000 repeats](https://github.com/softalpha0/Forklore/actions/runs/52414920555) | [**0 repeats**](https://github.com/softalpha0/Forklore/actions/runs/52426391012) |
| Killed while an app writes: agent, collector, power cuts | [Lines lost in 20 of 75 kills](#the-same-cases-with-fluent-bit), all of them power cuts | [**0 lines lost in 375 kills**](https://github.com/softalpha0/Forklore/actions/runs/52426391012) |

These numbers are from virtax 0.1.25. [On 0.1.27](#the-same-tests-on-virtax-0127) Forklore had 0 repeats and 0 lost lines again.

[The problem](#the-problem) · [What it does](#what-it-does) · [What is new](#what-is-new) · [See it](#see-it-without-a-server) · [How it works](#how-it-works) · [Results](#results) · [Fluent Bit](#the-same-cases-with-fluent-bit) · [Run it on your own server](#run-it-on-your-own-server) · [Use it](#use-it) · [Testing](#testing) · [Known limits](#known-limits) · [Layout](#layout) · [Credits](#credits)

## The problem

A machine that virtax starts from a point has the memory of the machine the point was taken of. If a log sender in it holds 50 unsent lines, every copy holds the same 50 and sends them again. In [our check](https://github.com/softalpha0/Forklore/actions/runs/52386553354), 50 lines reached a plain receiver 1,050 times from one machine and its 20 copies.

## What it does

- Stores each line once, however many copies hold it.
- Shows any machine's whole history, from before it was copied too.
- Has a copy deliver the lines of an original that is gone, under the original's name.
- Marks what a rolled-back machine wrote after the point as `undone`, and keeps it.
- Never drops a line it is unsure about. It keeps the line, marks it `uncertain` and says why.

From [a real run](https://github.com/softalpha0/Forklore/actions/runs/52396374484) ([saved](evidence/run-52396374484/levels-pipe-3-hooks-off/)): a copy of a copy of a copy, whose original was removed before it had sent anything.

```
$ forklore tree
mch_1acff75979dca69afec5  original  50 lines, 50 delivered by a copy
└─ mch_f323bb28689d40a20d15  level-1  50 lines
   └─ mch_a0757ae90d527fe7d704  level-2  50 lines
      └─ mch_396cec6fc08edbc7d9b3  level-3  50 lines

$ forklore logs level-3
2026-12-28T22:14:19.115Z  original  stdout  line 1  [inherited; delivered by level-1]
...
2026-12-28T22:14:20.348Z  level-3  stdout  line 51

$ forklore check
ok: 200 records, 200 lines, 0 proven repeats shown once, 0 uncertain
```

## What is new

A normal log collector takes the lines it is sent. It is not told that a machine was copied or rolled back. Forklore works with virtax to know:

- **It can prove which machine a line came from.** virtax gives every copy a new generation ID. Forklore saves that ID with each line, so it can tell a copy's lines from the original's.
- **A copy can deliver for an original that is gone.** If the original was removed before it sent its lines, a copy that holds them sends them, under the original's name.
- **Rolled-back lines are kept.** After `forklore rollback`, the lines written since the point are marked `undone`, not deleted.
- **It says when it is not sure.** A line it cannot prove is kept and marked `uncertain`, with the reason.

**Written for this hackathon:** the agent, the collector, the store, the commands, the page, the tests and the live demo's scripts. The [first commit](https://github.com/softalpha0/Forklore/commit/5614f79) is from 28 December 2026. Two small [protocol files](apps/forklore/proto), `guest.proto` and `hosted.proto`, follow virtax's own.

**Not ours:** virtax itself, which Forklore runs on unchanged, and these Rust libraries:

| For | Libraries |
|---|---|
| Talking to virtax and between agent and collector | tonic, tonic-prost, tonic-prost-build, prost, protox, tower, hyper-util |
| Doing many things at once | tokio, tokio-stream |
| The store | rusqlite, with SQLite |
| Hashes, JSON and system calls | sha2, serde_json, libc |

[Credits](#credits) has the links.

## See it without a server

Open **[softalpha0.github.io/Forklore](https://softalpha0.github.io/Forklore/)**. Or, without a network:

1. Open [`demo/forklore.html`](demo/forklore.html) on GitHub and press the download button at the top right ("Download raw file").
2. Open it with a double click.

![The tree on the left, the lines of web-2 on the right, with the undone ones struck through](demo/page.png)

It is `forklore page` with the store of [a real run](https://github.com/softalpha0/Forklore/actions/runs/52418900444): a machine that is gone and whose copy delivered its 50 lines, 8 copies of it, and two rollbacks. The page says so at the top. The store itself is [`demo/recorded.db`](demo/recorded.db). [`demo/README.md`](demo/README.md) has the commands to try on it.

## How it works

```mermaid
flowchart LR
  subgraph machine [each virtax machine]
    app -->|pipe| run[forklore run] --> agent
    app -->|log file| agent
    agent --> queue[(queue on disk)]
  end
  agent -.->|I am here| collector
  collector -->|pull by machine id| agent
  subgraph host
    collector --> store[(SQLite)]
    store --> cli[logs, tree, check, page]
  end
```

1. **The id.** virtax gives a machine a new random generation id each time it starts it from a point, before its processors run. The agent reads it before and after taking each line, and both readings are in the record.
2. **The record.** Each record holds the hash of the one before it, the id, a nonce, two clocks, where the line was, and the line. Its hash covers all of that. An inherited record has the same hash in every copy, so it is stored once.
3. **Lines not read yet.** Every copy reads what was waiting in a pipe or a file, under its own id. A pipe and a log only grow at the end, so when the agent looks and sees N bytes, those bytes were written by then. Copies inherit that knowledge. A line in those bytes gets the same origin in every copy (id, source, position), and two certain records of one origin are one line. Without that proof both are kept, and the copy's is marked.
4. **Who is who.** The collector pulls from a machine by its virtax id. Whoever answers is that machine, whatever its memory says. virtax counts every copy in the machine's memory, so the agent notices when a copy in between was missed.
5. **Order.** Lines are on the machine's disk before they leave the pipe. They are on the collector's disk before the machine lets them go.

| Case | What happens |
|---|---|
| The same record from many copies | Stored once |
| The same line, proved by its origin | Shown once. Both records stay in the store |
| The id changed while a line was taken | Kept, `uncertain` |
| The id cannot be read | Kept, `uncertain`, even when two records are equal |
| The line may be from before the copy | Kept, `uncertain` |

## Results

We tested on virtax 0.1.25 and 0.1.27, on GitHub's `ubuntu-24.04` runners. **Every number and example in this README is from 0.1.25**, except those under [The same tests on virtax 0.1.27](#the-same-tests-on-virtax-0127). The test app notes on the side which lines it wrote and in which machine, and the store is compared with that. Everything in the next two tables is from [one run](https://github.com/softalpha0/Forklore/actions/runs/52426391012), saved in [`evidence/run-52426391012/`](evidence/run-52426391012/).

### Copies, rollbacks and a full disk

| Case | Copies | Hooks | Lines written | Lines stored | Lost | Repeated without a mark | Uncertain |
|---|---|---|---|---|---|---|---|
| Unsent lines, pipe | 1 | off | 150 | 150 | 0 | 0 | 0 |
| Unsent lines, pipe | 5 | off | 350 | 350 | 0 | 0 | 0 |
| Unsent lines, pipe | 20 | off | 1,100 | 1,100 | 0 | 0 | 0 |
| Unsent lines, file | 5 | off | 350 | 350 | 0 | 0 | 0 |
| Unread, not seen by the agent, pipe | 5 | off | 350 | 600 | 0 | 0 | 250 |
| Unread, not seen by the agent, file | 5 | off | 350 | 600 | 0 | 0 | 250 |
| Unread, but seen by the agent, file | 3 | off | 40,400 | 40,400 | 0 | 0 | 200 |
| Log rotated just before the copy, file | 5 | off | 300 | 350 | 0 | 0 | 250 |
| Log moved into place after the copy, file | 5 | off | 350 | 600 | 0 | 0 | 250 |
| Log replaced while no agent ran, file | 3 | off | 190 | 250 | 0 | 0 | 60 |
| App writes on during the copy, pipe | 5 | off | 99,540 | 99,575 | 0 | 0 | 254 |
| App writes on during the copy, pipe | 5 | on | 98,595 | 98,615 | 0 | 0 | 345 |
| App writes on during the copy, file | 5 | off | 97,400 | 97,415 | 0 | 0 | 664 |
| App writes on during the copy, file | 5 | on | 45,365 | 45,380 | 0 | 0 | 365 |
| Copy of a copy of a copy, original removed | 3 | off | 200 | 200 | 0 | 0 | 0 |
| Copy of a copy of a copy, before any agent ran | 3 | off | 250 | 250 | 0 | 0 | 0 |
| Machine sleeps and wakes, then is copied, pipe | 2 | off | 200 | 200 | 0 | 0 | 0 |
| All in one: rescue, copies, two rollbacks | 8 | off | 195 | 205 | 0 | 0 | 10 |
| Rollback of a machine with two disks | 1 | off | 110 | 110 | 0 | 0 | 0 |
| Disk nearly full, then room again, pipe | 0 | off | 20,000 | 20,000 | 0 | 0 | 0 |

- "Lines stored" is higher than "Lines written" where a line was kept twice. Each time, the lines that nothing proves are marked `uncertain`.
- The cases where the app writes on kept 15 to 35 lines twice, marked. In all earlier full runs it was 0 to 290.
- In the two "not seen" cases the agent was held still, so nothing proved that the 50 waiting lines were the same in each copy. All 5 × 50 were kept and marked. The same goes for the 10 lines in the new file of the "rotated" case, which every copy has.
- The same goes for the lines of the "moved" and "replaced" cases that were in the new file before the agent first saw it. In "replaced" the rest of the old file was found and read too.
- In the "seen" case 91,638 repeats were proved and shown once.
- In the full-disk case the app had to wait after 6,695 lines, with 16 MiB free. It went on once there was room, and no line was lost.
- In the case "before any agent ran", one machine was copied before its agent could note its id. `tree` says so instead of naming a wrong parent.
- "All in one" is the case behind [the demo](#see-it-without-a-server). It has two rollbacks, one by `forklore rollback` and one by hand. Exactly the 15 and 5 lines written after the point were marked `undone`.

### Kills

375 kills, each with `kill -9` or a power cut, while an app writes 2,000 lines.

| Killed | Times | Lines written | Lines stored | Lost | Repeated without a mark | Uncertain |
|---|---|---|---|---|---|---|
| Agent, before a line is in its queue | 25 | 50,000 | 50,000 | 0 | 0 | 0 |
| Agent, after a line is in its queue | 25 | 50,000 | 50,000 | 0 | 0 | 0 |
| Agent, before its answer leaves | 25 | 50,000 | 50,000 | 0 | 0 | 0 |
| Agent, before it lets confirmed lines go | 25 | 50,000 | 50,000 | 0 | 0 | 0 |
| Agent, after it let confirmed lines go | 25 | 50,000 | 50,000 | 0 | 0 | 0 |
| Collector, before lines are stored | 25 | 50,000 | 50,000 | 0 | 0 | 0 |
| Collector, while lines are stored | 25 | 50,000 | 50,000 | 0 | 0 | 0 |
| Collector, before it confirms | 25 | 50,000 | 50,000 | 0 | 0 | 0 |
| Collector, after it confirmed | 25 | 50,000 | 50,000 | 0 | 0 | 0 |
| Agent, at any time | 25 | 79,183 | 85,265 | 0 | 0 | 15,836 |
| Collector, at any time | 25 | 79,780 | 79,914 | 0 | 0 | 1,215 |
| Machine, power cut at any time | 100 | 95,621 | 95,621 | 0 | 0 | 0 |

- In the nine "before" and "after" rows, the program dies at that exact place in its code.
- In the two other rows with the agent and the collector, the machine is also copied, before or after the kill. While the agent is down nothing can prove a waiting line, so 6,082 lines were kept twice there, marked.
- After a power cut, "lost" means: in the log on the machine's disk, and not in the store. What was only in the machine's memory is gone, and no tool can bring it back.

### The same cases with Fluent Bit

[Fluent Bit](https://github.com/fluent/fluent-bit) 5.2.2, the official image, in the same machines with the same test app, reading the same kind of log file. It is set up so that it loses nothing by itself: its place in the log and its queue are on disk, each part has to be confirmed, and it never gives up. Its whole config is here: [in each machine](tests/fluent-bit/agent.yaml), [the central one](tests/fluent-bit/central.yaml). [This run](https://github.com/softalpha0/Forklore/actions/runs/52414920555) is saved in [`evidence/run-52414920555/`](evidence/run-52414920555/).

| Case |  | Fluent Bit: lost | repeated, no mark | Forklore: lost | repeated, no mark | kept twice, marked |
|---|---|---|---|---|---|---|
| Unsent lines | 5 copies | 0 | 250 | 0 | 0 | 0 |
| Unsent lines | 20 copies | 0 | 1,000 | 0 | 0 | 0 |
| Unread lines | 5 copies | 0 | 250 | 0 | 0 | 250 |
| Log rotated just before the copy | 5 copies | 0 | 50 | 0 | 0 | 50 |
| App writes on during the copy | 5 copies | 0 | 3,590 | 0 | 0 | 15 |
| Copy of a copy of a copy, original removed | 3 copies | 0 | 100 | 0 | 0 | 0 |
| Agent, at any time | 25 kills | 0 | 0 | 0 | 0 | 6,082 |
| Machine, power cut at any time | 25 kills | 30,723 | 0 | 0 | 0 | 0 |
| Collector, at any time | 25 kills | 0 | 0 | 0 | 0 | 134 |

- **Where it does well:** without copies it lost and repeated nothing when it or the central one was killed, 25 times each. No copy made it lose a line.
- **A power cut:** in 20 of 25 rounds the part it was writing was damaged on the disk. It says `format check failed` and never sends it, and its saved place in the log is already past those lines. The app writes for less than a second here, so that one part holds nearly all of its lines. In normal use it would be about the last second of them. They are still in the machine's own log. In two more runs it was 18 and 17 rounds. In the other 5 rounds of this one no line had reached the disk yet when the power was cut, so nothing could be lost. What never reached the disk is not counted, and the same goes for Forklore, whose power was cut 100 times.
- **The app writes on:** its last lines came 944 s after the app had ended, as a copy first has to give up on the original's connection. That took 942 to 948 s in three runs, which repeated 2,180 to 3,685 lines. In three others it took 1 s at most, and 20,375 to 20,520 lines were repeated.
- After a copy, every copy sends the lines that were waiting once more, and nothing tells them apart from new ones. That is what Forklore is for.
- Forklore keeps lines twice too, where it cannot prove that they are the same. The difference is the mark.
- Fluent Bit's lines do not say which machine they are from, so they are counted by their text. A lost and a repeated line of the same text cancel out, which is to its advantage.
- Forklore's rows for its agent and collector are harder than Fluent Bit's: there the machine was also copied.

### The same tests on virtax 0.1.27

All of the above once more, on 30 December 2026, with nothing changed in Forklore: [the cases and the kills](https://github.com/softalpha0/Forklore/actions/runs/52667513059), [Fluent Bit](https://github.com/softalpha0/Forklore/actions/runs/52667518093) and [the live demo](https://github.com/softalpha0/Forklore/actions/runs/52667515460). Every job passed.

|  | Fluent Bit, 0.1.25 | Fluent Bit, 0.1.27 | Forklore, 0.1.25 | Forklore, 0.1.27 |
|---|---|---|---|---|
| Repeated without a mark: unsent lines, 20 copies | 1,000 | 1,000 | 0 | 0 |
| Repeated without a mark: app writes on, 5 copies | 3,590 | 2,510 | 0 | 0 |
| Kills in which lines were lost | 20 of 75 | 13 of 75 | 0 of 375 | 0 of 375 |
| Lines lost in them | 30,723 | 22,825 | 0 | 0 |
| Agent killed at any time: lines kept twice, marked | 0 | 0 | 6,082 | 11,113 |

- In all 20 cases on 0.1.27, Forklore lost no line and repeated none without a mark.
- The kills come at random moments, so the numbers move from run to run. For the last row, our saved runs on 0.1.25 range from 6,082 to 13,623.
- Fluent Bit lost lines in 13 of the 25 power cuts. In the other 12, no line had reached the disk yet.
- Both full tables: `python3 -B tests/machines/table.py evidence/run-52667513059 evidence/run-52667518093`

### More

The [failed runs](docs/RESULTS.md#failed-runs), each with its reason, and [the feasibility checks](docs/RESULTS.md#the-feasibility-checks) from before anything was built are in [`docs/RESULTS.md`](docs/RESULTS.md).

## Run it on your own server

**Use a spare server. virtax has no uninstall command**, and installing it adds a kernel module, services and network settings to the server.

[`live/install.sh`](live/install.sh) does all of the steps below on one new server, and adds our [live demo](live/README.md). By hand:

1. Install virtax: [virtax on one server](https://docs.virtax.dev/setup/install/one-server). We tested **virtax 0.1.25 and 0.1.27** on x86-64, and no other version. On one server, `cluster.toml` must name the network card, or virtax refuses it:

   ```toml
   [cluster.worker]
   outside = "eth0"
   ```

2. Build Forklore, one static program. You need [Rust](https://rustup.rs) and a C compiler:

   ```bash
   sudo apt-get install build-essential musl-tools && rustup target add x86_64-unknown-linux-musl
   ```

   ```bash
   cargo build --release --locked --target x86_64-unknown-linux-musl
   ```

   Put it on the server too, for the commands under [Use it](#use-it):

   ```bash
   sudo install -m 755 target/x86_64-unknown-linux-musl/release/forklore /usr/local/bin/forklore
   ```

3. Put it in an image at `/bin/forklore` and push that to a registry the server reaches. [`tests/machines/services.sh`](tests/machines/services.sh) does this for the tests.
4. Add Forklore to `cluster.toml`:

   ```toml
   [[cluster.host_services]]
   name = "forklore-collector"
   at = "10.64.255.250"
   image = "REGISTRY/forklore:TAG"
   command = ["/bin/forklore", "collector"]

   [[cluster.guest_services]]
   name = "forklore"
   image = "REGISTRY/forklore:TAG"
   command = ["/bin/forklore", "agent"]
   hooks = ["before-capture", "after-start-from-point", "after-wake"]
   ```

5. Apply it:

   ```bash
   virtax-install up cluster.toml
   ```

6. Give the store a place outside the service's own directory, which virtax replaces:

   ```bash
   sudo install -d -m 750 -o virtax-forklore-collector -g virtax-forklore-collector /var/lib/forklore
   ```

The collector listens on port 80 of `10.64.255.250`, an address inside virtax. A web server on the same host has to be given its own address: one that asks for port 80 of every address does not start.

## Use it

Create machines with `--service forklore --config 'forklore={"collector": "10.64.255.250", "files": ["/var/log/app.log"]}'`. An app that logs to its output is started with `/virtax/services/forklore/bin/forklore run -- COMMAND`.

Then, on the host, as root:

| Command | What it does |
|---|---|
| `forklore tree` | Shows which machine was copied from which |
| `forklore logs MACHINE` | Shows a machine's whole history. `--all` shows every line of every machine |
| `forklore check` | Checks every hash and every parent in the store |
| `forklore page` | Shows the same as a web page on `127.0.0.1:8080`, to this computer only. It shows 1,500 lines at a time. `--save FILE` makes one file of it that opens anywhere |
| `forklore rollback MACHINE POINT` | Stops the machine and starts a new one from its point, with all its disks as they were then. What it wrote since then is marked `undone` |
| `forklore undone OLD --by NEW` | Only marks, for a rollback you made yourself: NEW goes on in the place of OLD. `--not` takes the mark back |

`tree`, `logs` and `check` take `--json`. `rollback` runs virtax's own `vx`, so it needs `VIRTAX_API` and `VIRTAX_API_KEY` (`sudo -E`), and `--vx PATH` where `vx` is not on root's path.

To virtax a rollback and a copy are the same thing: a machine started from a point. Only you know which one you meant, so Forklore never guesses. Undone lines are never deleted.

## Testing

```bash
cargo test --workspace
```

The [Machines](.github/workflows/machines.yml) workflow installs virtax on GitHub's own runners and copies real machines. No key or account is needed. The [CI](.github/workflows/ci.yml) workflow also opens the page of a store with a million lines in Chrome.

The case from the feasibility checks where two copies wrote records with the same nonce and clocks has a test of its own: [same parent, nonce, clocks and text, and only the id differs](apps/forklore/src/store/tests.rs). Both records must be kept.

## Known limits

The five that matter most. [All of them](docs/LIMITS.md) are in `docs/LIMITS.md`.

1. **The generation id is read from a fixed place in memory that virtax does not document. It is confirmed only for virtax 0.1.25 and 0.1.27 on x86-64.** Where virtax's marker is not found there, lines are still kept, and all marked `uncertain`.
2. A few lines written around the moment of a copy are marked `uncertain`, new ones among them.
3. The proof relies on log files that only grow, or are emptied or replaced whole. A file rewritten in place is not supported, and what is still in the app's own buffer is not covered.
4. Whoever is root in a machine can write what they like into that machine's log. In a copy, root can also add lines under the name of the machine it was copied from. They show as `delivered by` that copy.
5. We tested on one server only. If the server itself restarts suddenly, lines not yet saved to disk are lost.

## Layout

| Path | What is there |
|---|---|
| `apps/forklore` | The program: agent, `run`, collector, store, commands |
| `packages/generation` | Reads the generation id |
| `packages/record` | The record, its hash, and what proves two lines are one |
| `tests/machines`, `tests/writer` | The tests on real machines, and their app |
| `tests/page` | The test of the page with a million lines, in a real browser |
| `tests/fluent-bit` | Fluent Bit's config, and its test |
| `gates` | The feasibility checks, as they were run |
| `demo` | The store of a real run, the page made of it, and commands to try |
| `live` | The live demo: one script for a new server, and the story it plays |
| `docs` | Known limits, failed runs, and the feasibility checks |
| `evidence` | Every saved run, failures too |

## Credits

Everything here was made during the virtax Holiday Hackathon, in December 2026. It uses [tonic](https://github.com/hyperium/tonic), [prost](https://github.com/tokio-rs/prost), [protox](https://github.com/andrewhickman/protox), [tokio](https://github.com/tokio-rs/tokio), [tower](https://github.com/tower-rs/tower), [hyper-util](https://github.com/hyperium/hyper-util), [rusqlite](https://github.com/rusqlite/rusqlite) with SQLite, [sha2](https://github.com/RustCrypto/hashes), [serde_json](https://github.com/serde-rs/json) and [libc](https://github.com/rust-lang/libc). The comparison runs the official image of [Fluent Bit](https://github.com/fluent/fluent-bit), unchanged, with a [busybox](https://busybox.net) shell beside it. The service messages in `apps/forklore/proto` follow virtax's own published protocol.

## License

[Apache-2.0](LICENSE).
