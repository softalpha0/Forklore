# Forklore

**One true log history for [virtax](https://github.com/boxd-sh/virtax) machines, even when they are copied.**

[![CI](https://github.com/softalpha0/Forklore/actions/workflows/ci.yml/badge.svg)](https://github.com/softalpha0/Forklore/actions/workflows/ci.yml)

**Status:** everything below works on real copied, rolled-back and killed machines, on one server.

**[See it on your own computer](#see-it-without-a-server)**, with data recorded from a real run.

[The problem](#the-problem) · [What it does](#what-it-does) · [See it](#see-it-without-a-server) · [How it works](#how-it-works) · [Results](#results) · [Fluent Bit](#the-same-cases-with-fluent-bit) · [Run it on your own server](#run-it-on-your-own-server) · [Use it](#use-it) · [Testing](#testing) · [Known limits](#known-limits) · [Layout](#layout) · [Credits](#credits)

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

## See it without a server

1. Open [`demo/forklore.html`](demo/forklore.html) on GitHub and press the download button at the top right ("Download raw file").
2. Open it with a double click. It needs no network.

![The tree on the left, the lines of web-2 on the right, with the undone ones struck through](demo/page.png)

It is `forklore page` with the store of [a real run](https://github.com/softalpha0/Forklore/actions/runs/52412406794): a machine that is gone and whose copy delivered its 50 lines, 8 copies of it, and two rollbacks. The page says so at the top. The store itself is [`demo/recorded.db`](demo/recorded.db), for all the commands:

```bash
cargo run --release -p forklore -- tree --store demo/recorded.db
```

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

virtax 0.1.25 on GitHub's `ubuntu-24.04` runners. The test app notes on the side which lines it wrote and in which machine, and the store is compared with that. Everything in the next two tables is from [one run](https://github.com/softalpha0/Forklore/actions/runs/52412406794), saved in [`evidence/run-52412406794/`](evidence/run-52412406794/).

### Copies, rollbacks and a full disk

| Case | Copies | Hooks | Lines written | Lines stored | Lost | Repeated without a mark | Uncertain |
|---|---|---|---|---|---|---|---|
| Unsent lines, pipe | 1 | off | 150 | 150 | 0 | 0 | 0 |
| Unsent lines, pipe | 5 | off | 350 | 350 | 0 | 0 | 0 |
| Unsent lines, pipe | 20 | off | 1,100 | 1,100 | 0 | 0 | 0 |
| Unsent lines, file | 5 | off | 350 | 350 | 0 | 0 | 0 |
| Unread, not seen by the agent, pipe | 5 | off | 350 | 600 | 0 | 0 | 250 |
| Unread, not seen by the agent, file | 5 | off | 350 | 600 | 0 | 0 | 250 |
| Unread, but seen by the agent, file | 3 | off | 40,400 | 40,400 | 0 | 0 | 100 |
| Log rotated just before the copy, file | 5 | off | 300 | 350 | 0 | 0 | 250 |
| App writes on during the copy, pipe | 5 | off | 99,135 | 99,185 | 0 | 0 | 364 |
| App writes on during the copy, pipe | 5 | on | 97,670 | 97,710 | 0 | 0 | 241 |
| App writes on during the copy, file | 5 | off | 99,520 | 99,530 | 0 | 0 | 469 |
| App writes on during the copy, file | 5 | on | 50,885 | 50,900 | 0 | 0 | 128 |
| Copy of a copy of a copy, original removed | 3 | off | 200 | 200 | 0 | 0 | 0 |
| Copy of a copy of a copy, before any agent ran | 3 | off | 250 | 250 | 0 | 0 | 0 |
| Machine sleeps and wakes, then is copied, pipe | 2 | off | 200 | 200 | 0 | 0 | 0 |
| All in one: rescue, copies, two rollbacks | 8 | off | 195 | 205 | 0 | 0 | 10 |
| Disk nearly full, then room again, pipe | 0 | off | 20,000 | 20,000 | 0 | 0 | 0 |

- "Lines stored" is higher than "Lines written" where a line was kept twice. Each time, the lines that nothing proves are marked `uncertain`.
- The cases where the app writes on kept 10 to 50 lines twice, marked. In all earlier full runs it was 0 to 290.
- In the two "not seen" cases the agent was held still, so nothing proved that the 50 waiting lines were the same in each copy. All 5 × 50 were kept and marked. The same goes for the 10 lines in the new file of the "rotated" case, which every copy has.
- In the "seen" case 98,721 repeats were proved and shown once.
- In the full-disk case the app had to wait after 6,695 lines, with 16 MiB free. It went on once there was room, and no line was lost.
- In the case "before any agent ran", one machine was copied before its agent could note its id. `tree` says so instead of naming a wrong parent.
- "All in one" is the run behind [the demo](#see-it-without-a-server). It has two rollbacks, one by `forklore rollback` and one by hand. Exactly the 15 and 5 lines written after the point were marked `undone`.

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
| Agent, at any time | 25 | 71,214 | 79,684 | 0 | 0 | 13,641 |
| Collector, at any time | 25 | 78,121 | 78,227 | 0 | 0 | 887 |
| Machine, power cut at any time | 100 | 96,642 | 96,642 | 0 | 0 | 0 |

- In the nine "before" and "after" rows, the program dies at that exact place in its code.
- In the two other rows with the agent and the collector, the machine is also copied, before or after the kill. While the agent is down nothing can prove a waiting line, so 8,470 lines were kept twice there, marked.
- After a power cut, "lost" means: in the log on the machine's disk, and not in the store. What was only in the machine's memory is gone, and no tool can bring it back.

### The same cases with Fluent Bit

[Fluent Bit](https://github.com/fluent/fluent-bit) 5.2.2, the official image, in the same machines with the same test app, reading the same kind of log file. It is set up so that it loses nothing by itself: its place in the log and its queue are on disk, each part has to be confirmed, and it never gives up. Its whole config is here: [in each machine](tests/fluent-bit/agent.yaml), [the central one](tests/fluent-bit/central.yaml). [This run](https://github.com/softalpha0/Forklore/actions/runs/52414920555) is saved in [`evidence/run-52414920555/`](evidence/run-52414920555/).

| Case |  | Fluent Bit: lost | repeated, no mark | Forklore: lost | repeated, no mark | kept twice, marked |
|---|---|---|---|---|---|---|
| Unsent lines | 5 copies | 0 | 250 | 0 | 0 | 0 |
| Unsent lines | 20 copies | 0 | 1,000 | 0 | 0 | 0 |
| Unread lines | 5 copies | 0 | 250 | 0 | 0 | 250 |
| Log rotated just before the copy | 5 copies | 0 | 50 | 0 | 0 | 50 |
| App writes on during the copy | 5 copies | 0 | 3,590 | 0 | 0 | 10 |
| Copy of a copy of a copy, original removed | 3 copies | 0 | 100 | 0 | 0 | 0 |
| Agent, at any time | 25 kills | 0 | 0 | 0 | 0 | 8,470 |
| Machine, power cut at any time | 25 kills | 30,723 | 0 | 0 | 0 | 0 |
| Collector, at any time | 25 kills | 0 | 0 | 0 | 0 | 106 |

- **Where it does well:** without copies it lost and repeated nothing when it or the central one was killed, 25 times each. No copy made it lose a line.
- **A power cut:** in 20 of 25 rounds the part it was writing was damaged on the disk. It says `format check failed` and never sends it, and its saved place in the log is already past those lines. The app writes for less than a second here, so that one part holds nearly all of its lines. In normal use it would be about the last second of them. They are still in the machine's own log. What never reached the disk is not counted, and the same goes for Forklore, whose power was cut 100 times.
- **The app writes on:** its last lines came 944 s after the app had ended, as a copy first has to give up on the original's connection. That took 942 to 948 s in three runs of four, and 1 s in the other. The four runs repeated 2,180, 3,685, 20,415 and 3,590 lines.
- After a copy, every copy sends the lines that were waiting once more, and nothing tells them apart from new ones. That is what Forklore is for.
- Forklore keeps lines twice too, where it cannot prove that they are the same. The difference is the mark.
- Fluent Bit's lines do not say which machine they are from, so they are counted by their text. A lost and a repeated line of the same text cancel out, which is to its advantage.
- Forklore's rows for its agent and collector are harder than Fluent Bit's: there the machine was also copied.

### Failed runs

Every failed run is saved too:

| Run | Failed | Why |
|---|---|---|
| [52396374484](https://github.com/softalpha0/Forklore/actions/runs/52396374484) | 2 of 12 jobs | The test could not find the agent's process to hold it still |
| [52401512630](https://github.com/softalpha0/Forklore/actions/runs/52401512630) | 1 of 15 jobs, twice | The test app wrote its last 100 lines to a file that was not followed |
| [52403210311](https://github.com/softalpha0/Forklore/actions/runs/52403210311) | 2 of 15 jobs | `tree` showed a copy of a copy under the wrong machine: a fault in Forklore, fixed since. And the test had too little time to fill a disk |
| [52405791628](https://github.com/softalpha0/Forklore/actions/runs/52405791628) | 2 of 30 jobs | `forklore undone` could not find the new machine, as virtax forgets the point: a fault in Forklore, fixed since. And 3 kills came while the machine was held still for its copy |
| [52409621476](https://github.com/softalpha0/Forklore/actions/runs/52409621476) | 1 of 31 jobs | After 2 of 25 power cuts the test looked for the machine's report too late. Nothing was lost in the other 23 |
| [52405791868](https://github.com/softalpha0/Forklore/actions/runs/52405791868), [52407321263](https://github.com/softalpha0/Forklore/actions/runs/52407321263) | All Fluent Bit cases | virtax did not get a sign-in for the registry with its image |
| [52407732732](https://github.com/softalpha0/Forklore/actions/runs/52407732732) | All Fluent Bit cases | 8 of 9 were green, but all were wrong: no machine could reach the central one. Now each case first has 50 of 50 lines arrive |
| [52408588332](https://github.com/softalpha0/Forklore/actions/runs/52408588332) | 3 Fluent Bit cases | Green, but unfair to it: we had turned its checksums on, and it threw away parts after a kill. And we did not wait for its last lines |
| [52409468074](https://github.com/softalpha0/Forklore/actions/runs/52409468074), [52410816500](https://github.com/softalpha0/Forklore/actions/runs/52410816500), [52413118828](https://github.com/softalpha0/Forklore/actions/runs/52413118828) | Fluent Bit kill cases, cancelled | The first still had the checksums on. In all three the test waited too long for a part that is never sent |

### The feasibility checks

virtax 0.1.25 on GitHub's `ubuntu-24.04` runners, 28 December 2026. Every saved run, including the failed ones, is in [`evidence/`](evidence/).

| Check | Result |
|---|---|
| 1. A simple log sender repeats lines after a copy | Yes. 50 unsent lines arrived 1,050 times from an original and 20 copies |
| 2. A copy's first new records have fresh random numbers | Not reliably. See below |
| 3. A guest and a host service run, and data is pulled by machine id | Yes. 27 of 27 checks in each run that reached the test |

Check 2 with hooks off, runs 2 to 5:

| Processors | Copies | First new record repeats the original's nonce | Longest time until the last repeat |
|---|---|---|---|
| 1 | 750 | 3 | 1.2 ms |
| 2 | 750 | 592 | 87.6 ms |

- Two copies once wrote 2 records each with the same nonce and the same two clock readings, to the nanosecond. Only the parent in the hash told those records apart. No record written after a copy had the same full hash as another machine's.
- So check 2 failed as it was written. virtax's generation id was different in all 1,500 copies, and it is part of every record now. The raw records behind the two pairs are in [`evidence/run-52394409322/keep/`](evidence/run-52394409322/keep/round-05-raw.csv).

Runs: [1](https://github.com/softalpha0/Forklore/actions/runs/52386553354), [2](https://github.com/softalpha0/Forklore/actions/runs/52387936600), [3](https://github.com/softalpha0/Forklore/actions/runs/52389076267), [4](https://github.com/softalpha0/Forklore/actions/runs/52390550674), [5](https://github.com/softalpha0/Forklore/actions/runs/52391649736), and [the check of the full hash](https://github.com/softalpha0/Forklore/actions/runs/52392682769). Runs 1 to 4 each have failed jobs. Most were image downloads; one in run 1 was a mistake in the test script.

To total the saved runs: `python3 -B gates/scripts/report.py 52387936600 52389076267 52390550674 52391649736`

## Run it on your own server

**Use a spare server. virtax has no uninstall command**, and installing it adds a kernel module, services and network settings to the server.

1. Install virtax: [virtax on one server](https://docs.virtax.dev/setup/install/one-server). We tested **virtax 0.1.25** on x86-64, and no other version.
2. Build Forklore, one static program:

   ```bash
   sudo apt-get install musl-tools && rustup target add x86_64-unknown-linux-musl
   ```

   ```bash
   cargo build --release --locked --target x86_64-unknown-linux-musl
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

## Use it

Create machines with `--service forklore --config 'forklore={"collector": "10.64.255.250", "files": ["/var/log/app.log"]}'`. An app that logs to its output is started with `/virtax/services/forklore/bin/forklore run -- COMMAND`.

Then, on the host, as root:

| Command | What it does |
|---|---|
| `forklore tree` | Shows which machine was copied from which |
| `forklore logs MACHINE` | Shows a machine's whole history. `--all` shows every line of every machine |
| `forklore check` | Checks every hash and every parent in the store |
| `forklore page` | Shows the same as a web page on `127.0.0.1:8080`, to this computer only. `--save FILE` makes one file of it that opens anywhere |
| `forklore rollback MACHINE POINT` | Stops the machine and starts a new one from its point. What it wrote since then is marked `undone` |
| `forklore undone OLD --by NEW` | Only marks, for a rollback you made yourself: NEW goes on in the place of OLD. `--not` takes the mark back |

`tree`, `logs` and `check` take `--json`. `rollback` runs virtax's own `vx`, so it needs `VIRTAX_API` and `VIRTAX_API_KEY` (`sudo -E`), and `--vx PATH` where `vx` is not on root's path.

To virtax a rollback and a copy are the same thing: a machine started from a point. Only you know which one you meant, so Forklore never guesses. Undone lines are never deleted.

## Testing

```bash
cargo test --workspace
```

The [Machines](.github/workflows/machines.yml) workflow installs virtax on GitHub's own runners and copies real machines. No key or account is needed.

The case from the feasibility checks where two copies wrote records with the same nonce and clocks has a test of its own: [same parent, nonce, clocks and text, and only the id differs](apps/forklore/src/store/tests.rs). Both records must be kept.

## Known limits

- **The generation id is read from a fixed place in memory that virtax does not document. It is confirmed only for virtax 0.1.25 on x86-64.** Only [one file](packages/generation/src/lib.rs) knows the place, and it checks virtax's marker at every reading. Where the marker is not found, lines are still kept, and all marked `uncertain`.
- A few lines written around the moment of a copy are marked `uncertain`, new ones among them.
- Lines that were in a file before the agent first looked at it are marked `uncertain`.
- The proof relies on log files that only grow, or are emptied or replaced whole. A file rewritten in place is not supported.
- If a file is emptied and grows past its old size between two looks (10 ms), or is replaced while no agent runs, lines can be missed.
- What is still in the app's own buffer is not covered. Neither are lines that no surviving machine holds.
- A log file that was written elsewhere and then moved into place after a copy is taken as new. If it was written before the copy, each copy keeps its lines without a mark.
- A machine that is copied in the first moments after it was started, before its agent could note its id, is not known to its copies. `tree` then shows them under the nearest machine that is known, with `a copy in between was not seen`. No line is lost by that.
- A line longer than 16 KiB is kept in pieces.
- **A full disk.** Lines wait on the machine's disk until the collector has them. The agent stops taking lines while less than 64 MiB of the disk is free (a tenth of it, on a disk under 640 MiB). Nothing is dropped: lines wait in the log file, or in the pipe. A pipe holds about 64 KiB, so an app that logs through one then waits too, until there is room.
- The collector reads at most 4 MiB of one answer. An agent sends about 1 MiB at a time. A larger answer is refused whole, and nothing of it is stored.
- Whoever is root in a machine can write what they like into that machine's log. In a copy, root can also add lines under the name of the machine it was copied from. They show as `delivered by` that copy.
- `forklore rollback` takes on machines with one disk. The new machine has a new id and a new address. The old one stays, stopped, with its disk.
- A line that the agent had not read yet at the point is in both machines after a rollback: `undone` in the old one, `uncertain` in the new one.
- The web page reads the whole store at once. It is made for looking at tests and small clusters, not at millions of lines.
- We tested on one server only. Moving a running machine between servers is not tested.
- If the server itself restarts suddenly, lines not yet saved to disk are lost.

## Layout

| Path | What is there |
|---|---|
| `apps/forklore` | The program: agent, `run`, collector, store, commands |
| `packages/generation` | Reads the generation id |
| `packages/record` | The record, its hash, and what proves two lines are one |
| `tests/machines`, `tests/writer` | The tests on real machines, and their app |
| `tests/fluent-bit` | Fluent Bit's config, and its test |
| `gates` | The feasibility checks, as they were run |
| `demo` | The store of a real run, and the page made of it |
| `evidence` | Every saved run, failures too |

## Credits

Everything here was made during the virtax Holiday Hackathon, in December 2026. It uses [tonic](https://github.com/hyperium/tonic), [prost](https://github.com/tokio-rs/prost), [protox](https://github.com/andrewhickman/protox), [tokio](https://github.com/tokio-rs/tokio), [tower](https://github.com/tower-rs/tower), [hyper-util](https://github.com/hyperium/hyper-util), [rusqlite](https://github.com/rusqlite/rusqlite) with SQLite, [sha2](https://github.com/RustCrypto/hashes), [serde_json](https://github.com/serde-rs/json) and [libc](https://github.com/rust-lang/libc). The comparison runs the official image of [Fluent Bit](https://github.com/fluent/fluent-bit), unchanged, with a [busybox](https://busybox.net) shell beside it. The service messages in `apps/forklore/proto` follow virtax's own published protocol.
