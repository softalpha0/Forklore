"""Reads what `gate nonce` saved and compares a copy's records with the original's.

Whether a record was written after the copy is decided by the machine's generation id, which virtax
changes before a copy's processors run. It is never decided by the nonce or the time under test.
"""

import collections
import csv
import gzip
import struct

HEAD = struct.Struct("<QQQ")
RECORD = struct.Struct("<QQQ16sQ")

Record = collections.namedtuple("Record", "before monotonic wall nonce after")

#: The first new records looked at on their own: what an agent writes first after a copy.
FIRST = (1, 10, 100)


class Dump:
    def __init__(self, data):
        self.start, self.end, self.carried = HEAD.unpack_from(data)
        self.records = [Record(*one) for one in RECORD.iter_unpack(data[HEAD.size:])]
        if len(self.records) != self.end - self.start:
            raise ValueError(f"{len(self.records)} records, not {self.end - self.start}")
        #: The first record touched by the copy: its last field at least was read after it.
        old = self.records[0].before
        self.changed = next(
            (self.start + at for at, one in enumerate(self.records) if one.after != old), self.end
        )

    def new(self):
        """The records written whole after the copy."""
        old = self.records[0].before
        return [one for one in self.records if one.before != old]

    def straddling(self):
        """The record the copy cut in two, if one was being written: begun before it, ended after."""
        old = self.records[0].before
        return [one for one in self.records if one.before == old and one.after != old]


def whole(one):
    """What a record's hash would cover, the parent and a constant text aside."""
    return one.nonce, one.monotonic, one.wall


def compare(original, copies, number):
    """One row for each copy: its new records against the original's and the other copies'.

    What a collector that goes by the hash alone, and by the PRD's rule, does with a new record:
    fresh      its nonce is no other machine's: a split, plain to see
    uncertain  its nonce is another machine's too, but the clocks differ: another hash, so both are
               kept, and the repeated nonce is there to see
    dropped    nonce and both clocks are another machine's: the same hash, taken for an inherited record
    """
    old = original.records[0].before
    kept = {one.nonce: one for one in original.records}
    kept_whole = {whole(one) for one in original.records}
    new_of = {name: dump.new() for name, dump in copies.items()}

    # Every use of a nonce after the copy, by any machine: how near did two of them come in time?
    uses, coarse = collections.defaultdict(list), {1_000: collections.Counter(), 1_000_000: collections.Counter()}
    everyone = {"original": original.records, **new_of}
    for name, records in everyone.items():
        for one in records:
            uses[one.nonce].append(one.monotonic)
            for step, seen in coarse.items():
                seen[one.nonce, one.monotonic // step, one.wall // step] += 1
    # For each nonce used more than once, the least time between two uses of it.
    gaps = {}
    for nonce, times in uses.items():
        if len(times) > 1:
            times.sort()
            gaps[nonce] = min(later - earlier for earlier, later in zip(times, times[1:]))
    whole_uses = collections.Counter(whole(one) for records in everyone.values() for one in records)

    rows = []
    for name, dump in copies.items():
        new, cut = new_of[name], dump.straddling()
        repeats = [one.nonce in kept for one in new]
        inherited = [one for one in dump.records if one.after == old]
        window = max((at for at, repeat in enumerate(repeats) if repeat), default=-1) + 1
        nearest = min((gaps[one.nonce] for one in new if one.nonce in gaps), default="")
        shared = [one for one in new if one.nonce in gaps]
        dropped = [one for one in new if whole_uses[whole(one)] > 1]
        row = {
            "round": number,
            "copy": name,
            "generation_id": f"{new[0].before:016x}" if new else "",
            "inherited_checked": len(inherited),
            "inherited_equal_to_original": sum(whole(one) in kept_whole for one in inherited),
            "new_records": len(new),
        }
        for first in FIRST:
            row[f"repeated_in_first_{first}"] = sum(repeats[:first])
        row |= {
            "repeated_with_original": sum(repeats),
            "records_until_last_repeat": window,
            "ns_until_last_repeat": new[window - 1].monotonic - new[0].monotonic if window else 0,
            "window_ended_in_view": int(window < len(new)),
            "fresh": len(new) - len(shared),
            "uncertain": len(shared) - len(dropped),
            "dropped": len(dropped),
            "dropped_if_clocks_were_in_us": sum(
                coarse[1_000][one.nonce, one.monotonic // 1_000, one.wall // 1_000] > 1 for one in new
            ),
            "dropped_if_clocks_were_in_ms": sum(
                coarse[1_000_000][one.nonce, one.monotonic // 1_000_000, one.wall // 1_000_000] > 1 for one in new
            ),
            "nearest_ns_between_two_uses_of_a_nonce": nearest,
            "cut_records": len(cut),
            "cut_same_as_original": sum(whole(one) in kept_whole for one in cut),
        }
        rows.append(row)
    return rows


def table(path, rows):
    if not rows:
        return
    with open(path, "w", newline="") as file:
        writer = csv.DictWriter(file, rows[0].keys())
        writer.writeheader()
        writer.writerows(rows)


def keep(path, original, copies, most=2000):
    """The raw records themselves: each copy's inherited tail and first new ones, and the original's beside them."""
    with gzip.open(path, "wt", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(["machine", "sequence", "generation_before", "generation_after", "monotonic", "wall", "nonce"])
        for name, dump in [("original", original), *copies.items()]:
            for at, one in enumerate(dump.records[:most]):
                writer.writerow(
                    [name, dump.start + at, f"{one.before:016x}", f"{one.after:016x}", one.monotonic, one.wall, one.nonce.hex()]
                )


def summary(rows):
    total = lambda key: sum(row[key] for row in rows)
    some = lambda key: sum(row[key] > 0 for row in rows)
    near = [row["nearest_ns_between_two_uses_of_a_nonce"] for row in rows]
    return {
        "copies": len(rows),
        "distinct_generation_ids": len({row["generation_id"] for row in rows}),
        "copies_whose_first_new_record_repeats": some("repeated_in_first_1"),
        "copies_with_a_repeat_in_first_10": some("repeated_in_first_10"),
        "copies_with_a_repeat_in_first_100": some("repeated_in_first_100"),
        "copies_with_any_repeat": some("repeated_with_original"),
        "copies_whose_window_ended_in_view": total("window_ended_in_view"),
        "new_records": total("new_records"),
        "repeated_with_original": total("repeated_with_original"),
        "fresh": total("fresh"),
        "uncertain": total("uncertain"),
        "dropped": total("dropped"),
        "dropped_if_clocks_were_in_us": total("dropped_if_clocks_were_in_us"),
        "dropped_if_clocks_were_in_ms": total("dropped_if_clocks_were_in_ms"),
        "nearest_ns_between_two_uses_of_a_nonce": min((one for one in near if one != ""), default=None),
        "most_records_until_last_repeat": max((row["records_until_last_repeat"] for row in rows), default=0),
        "longest_ns_until_last_repeat": max((row["ns_until_last_repeat"] for row in rows), default=0),
        "cut_records": total("cut_records"),
        "cut_same_as_original": total("cut_same_as_original"),
        "inherited_checked": total("inherited_checked"),
        "inherited_equal_to_original": total("inherited_equal_to_original"),
    }
