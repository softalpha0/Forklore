# Known limits

Every limit that we know of. The [README](../README.md#known-limits) has the five that matter most.

## Which lines are proven

- **The generation id is read from a fixed place in memory that virtax does not document. It is confirmed only for virtax 0.1.25 and 0.1.27 on x86-64.** Only [one file](../packages/generation/src/lib.rs) knows the place, and it checks virtax's marker at every reading. Where the marker is not found, lines are still kept, and all marked `uncertain`.
- A few lines written around the moment of a copy are marked `uncertain`, new ones among them.
- Lines that were in a file before the agent first looked at it are marked `uncertain`, unless the file was provably made after the copy.
- That proof is the time at which the file was made. It needs a filesystem that keeps this time, as ext4, XFS and Btrfs do. On others, such lines are marked `uncertain`.
- Copying a file from another filesystem into the log's place makes a new file. Its lines count as written then, so each copy keeps them without a mark. Moving it within one filesystem is safe: its lines are marked.
- If a machine's clock is set back while its agent is not running, the time at which a file was made can mislead in the same way. While the agent runs, it notices.

## Which lines can be missed

- The proof relies on log files that only grow, or are emptied or replaced whole. A file rewritten in place is not supported.
- If a file is emptied and grows past its old size between two looks (10 ms), lines can be missed.
- If a file is replaced while no agent runs, the old one is looked for in the same folder. What was left in it is missed if it was compressed or moved to another folder by then. If it was replaced more than once, the files in between are missed. The agent says in its own log when it cannot find the old file.
- What is still in the app's own buffer is not covered. Neither are lines that no surviving machine holds.
- If the server itself restarts suddenly, lines not yet saved to disk are lost.

## Machines

- A machine that is copied in the first moments after it was started, before its agent could note its id, is not known to its copies. `tree` then shows them under the nearest machine that is known, with `a copy in between was not seen`. No line is lost by that.
- Whoever is root in a machine can write what they like into that machine's log. In a copy, root can also add lines under the name of the machine it was copied from. They show as `delivered by` that copy.
- After `forklore rollback` the new machine has a new id and a new address. The old one stays, stopped, with its disks.
- A line that the agent had not read yet at the point is in both machines after a rollback: `undone` in the old one, `uncertain` in the new one.

## Size

- **A full disk.** Lines wait on the machine's disk until the collector has them. The agent stops taking lines while less than 64 MiB of the disk is free (a tenth of it, on a disk under 640 MiB). Nothing is dropped: lines wait in the log file, or in the pipe. A pipe holds about 64 KiB, so an app that logs through one then waits too, until there is room.
- The collector reads at most 4 MiB of one answer. An agent sends about 1 MiB at a time. A larger answer is refused whole, and nothing of it is stored.
- A line longer than 16 KiB is stored in pieces. `logs`, `tree` and the page show them as one line. `check` and `--json` count and show the pieces.
- If a machine is copied in the middle of such a line, `logs --all` shows the piece that each copy finished by itself, because it is not proven to be the same.
- The page is tested with a million lines. It shows 1,500 at a time. A saved page holds every line, so its file is large: 48 MB for a million short lines.
- The store only grows. Forklore has no command that deletes old lines.

## Not tested

- More than one server, and moving a running machine between servers.
- virtax on arm64, and any virtax but 0.1.25 and 0.1.27.
