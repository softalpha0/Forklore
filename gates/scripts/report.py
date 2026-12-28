"""Totals the saved runs. Every figure comes from a result file under evidence/, none is typed in.

usage: python3 gates/scripts/report.py RUN_ID...
"""

import csv
import json
import pathlib
import sys

import analyse

evidence = pathlib.Path(__file__).resolve().parents[2] / "evidence"
gate1, gate2, gate3, unfinished = [], {1: [], 2: []}, [], []
for run in sys.argv[1:]:
    for line in (evidence / f"run-{run}/jobs.tsv").read_text().splitlines():
        name, conclusion, _, _, _, link = line.split("\t")
        if name == "build":
            continue
        place = evidence / f"run-{run}/{name}"
        if not (place / "result.json").exists():
            unfinished.append((run, name, f"{conclusion} before the test began, see its job.log.gz", link))
            continue
        result = json.loads((place / "result.json").read_text())
        if not result["ok"]:
            unfinished.append((run, name, result.get("error") or "; ".join(result["errors"]), link))
        elif result["gate"] == 1:
            gate1.append((run, result, link))
        elif result["gate"] == 3:
            gate3.append((run, result, link))
        else:
            with open(place / "copies.csv", newline="") as file:
                for row in csv.DictReader(file):
                    gate2[result["cpus"]].append(
                        {key: int(value) if value.lstrip("-").isdigit() and key != "generation_id" else value for key, value in row.items()}
                    )

print("Gate 1: copies, lines written, received, distinct, repeated")
for run, result, _ in sorted(gate1, key=lambda one: (one[1]["copies"], one[0])):
    print(f"  {result['copies']:3} {result['lines_written']:4} {result['lines_received']:5} "
          f"{result['distinct_lines']:4} {result['repeated_lines']:5}   run {run}")
for cpus, rows in gate2.items():
    print(f"Gate 2, {cpus} processor(s)")
    for key, value in analyse.summary(rows).items():
        print(f"  {key}: {value}")
    windows = sorted(row["ns_until_last_repeat"] for row in rows if row["repeated_with_original"])
    if windows:
        print(f"  median_ns_until_last_repeat: {windows[len(windows) // 2]}")
print("Gate 3")
for run, result, _ in gate3:
    print(f"  {result['checks_passed']} of {result['checks_made']} checks   run {run}")
    if "generation_ids_all_differ" in result:
        print(f"    guest services read their generation ids, all different: {result['generation_ids_all_differ']}")
print("Jobs that gave no result")
for run, name, why, link in unfinished:
    print(f"  {name}: {why}\n    {link}")
