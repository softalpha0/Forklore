# Forklore

Forklore collects logs from [virtax](https://github.com/boxd-sh/virtax) machines and keeps one true history, even when machines are copied, rolled back or killed.

**Status:** feasibility checks only. The product is not built yet. The checks live in [`gates/`](gates/) and run on GitHub-hosted runners against one pinned virtax release ([`gates/virtax.version`](gates/virtax.version)).

## Feasibility results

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
- virtax's generation id was different in all 1,500 copies. It is not part of the record yet.

Runs: [1](https://github.com/softalpha0/Forklore/actions/runs/52386553354), [2](https://github.com/softalpha0/Forklore/actions/runs/52387936600), [3](https://github.com/softalpha0/Forklore/actions/runs/52389076267), [4](https://github.com/softalpha0/Forklore/actions/runs/52390550674), [5](https://github.com/softalpha0/Forklore/actions/runs/52391649736), and [the check of the full hash](https://github.com/softalpha0/Forklore/actions/runs/52392682769). Runs 1 to 4 each have failed jobs. Most were image downloads; one in run 1 was a mistake in the test script.

To total the saved runs: `python3 -B gates/scripts/report.py 52387936600 52389076267 52390550674 52391649736`
