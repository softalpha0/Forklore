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
    """One row for each copy.

    repeated     its nonce is also one of the original's or of another copy's new records
    same_record  its nonce and both clocks are: the hash would be the same, and a collector would
                 take a new record for an inherited one and drop it
    """
    kept = {one.nonce: one for one in original.records}
    kept_whole = {whole(one) for one in original.records}
    others, others_whole = collections.Counter(), collections.Counter()
    for dump in copies.values():
        others.update({one.nonce for one in dump.new()})
        others_whole.update({whole(one) for one in dump.new()})

    rows = []
    for name, dump in copies.items():
        new, cut = dump.new(), dump.straddling()
        repeats = [one.nonce in kept for one in new]
        inherited = [one for one in dump.records if one.after == dump.records[0].before]
        window = max((at for at, repeat in enumerate(repeats) if repeat), default=-1) + 1
        row = {
            "round": number,
            "copy": name,
            "inherited_checked": len(inherited),
            "inherited_equal_to_original": sum(whole(one) in kept_whole for one in inherited),
            "new_records": len(new),
        }
        for first in FIRST:
            row[f"repeated_in_first_{first}"] = sum(repeats[:first])
        row |= {
            "repeated_with_original": sum(repeats),
            "same_record_as_original": sum(whole(one) in kept_whole for one in new),
            "repeated_with_other_copies": sum(others[one.nonce] > 1 for one in new),
            "same_record_as_other_copies": sum(others_whole[whole(one)] > 1 for one in new),
            "records_until_last_repeat": window,
            "ns_until_last_repeat": new[window - 1].monotonic - new[0].monotonic if window else 0,
            "ns_from_carry_to_first_new": "" if not new else new[0].wall - dump.carried,
            "cut_records": len(cut),
            "cut_nonce_repeated": sum(one.nonce in kept for one in cut),
            "cut_same_record": sum(whole(one) in kept_whole for one in cut),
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
    return {
        "copies": len(rows),
        "copies_first_record_repeats_original_nonce": some("repeated_in_first_1"),
        "copies_any_of_first_10_repeat": some("repeated_in_first_10"),
        "copies_any_of_first_100_repeat": some("repeated_in_first_100"),
        "copies_with_any_repeat": some("repeated_with_original"),
        "new_records": total("new_records"),
        "new_records_repeating_original_nonce": total("repeated_with_original"),
        "new_records_identical_to_original": total("same_record_as_original"),
        "new_records_repeating_another_copys_nonce": total("repeated_with_other_copies"),
        "new_records_identical_to_another_copys": total("same_record_as_other_copies"),
        "most_records_until_last_repeat": max((row["records_until_last_repeat"] for row in rows), default=0),
        "longest_ns_until_last_repeat": max((row["ns_until_last_repeat"] for row in rows), default=0),
        "cut_records": total("cut_records"),
        "cut_records_repeating_nonce": total("cut_nonce_repeated"),
        "cut_records_identical": total("cut_same_record"),
        "inherited_checked": total("inherited_checked"),
        "inherited_equal_to_original": total("inherited_equal_to_original"),
    }
