# More results

The main results are in the [README](../README.md#results). Here are the runs that failed, and the checks from before anything was built.

## Failed runs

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
| [52423438319](https://github.com/softalpha0/Forklore/actions/runs/52423438319) | 2 of 34 jobs | The new case with two disks did not find a module of the tests. The new case of a replaced log was too strict: lines that were in the new file before the agent's first look are rightly in doubt |
| [52425415095](https://github.com/softalpha0/Forklore/actions/runs/52425415095) | 1 of 34 jobs, 8 cancelled | `forklore rollback` started the new machine without the place where its second disk was mounted: a fault in Forklore, fixed since. The rest was cancelled for the run with the fix |
| [52426697416](https://github.com/softalpha0/Forklore/actions/runs/52426697416), [52427070356](https://github.com/softalpha0/Forklore/actions/runs/52427070356), [52427713805](https://github.com/softalpha0/Forklore/actions/runs/52427713805) | The live demo's install | Three faults in its script: it asked for a second Docker, did not name the server's network card to virtax, and let the web server ask for port 80 of every address, where the collector has one |
| [52429159699](https://github.com/softalpha0/Forklore/actions/runs/52429159699), [52429917001](https://github.com/softalpha0/Forklore/actions/runs/52429917001) | 1 of 2 live demo jobs | A bare Ubuntu 26.04 lacked the C library's files for the build. Then the build was good, and the check after it was wrong |
| [52439914745](https://github.com/softalpha0/Forklore/actions/runs/52439914745) | 1 of 4 live demo jobs | Deleting the server on the stand-in for AWS left its key pair and network card. That plan was dropped, and its scripts are gone |
| [52442525135](https://github.com/softalpha0/Forklore/actions/runs/52442525135) | 1 of 3 live demo jobs | The script that looks at the page from outside was not marked as one to run. The three stories before it were good |
| [52452609318](https://github.com/softalpha0/Forklore/actions/runs/52452609318) | 1 of 3 live demo jobs | The test itself: it deleted a file of systemd-resolved, which was still running and wrote it again. It stopped before the demo was installed |
| [52457645596](https://github.com/softalpha0/Forklore/actions/runs/52457645596) | 1 of 3 live demo jobs | On purpose: a new check, run before the repair. A second install stopped the web server long before the new page was due. With the repair [the same check passes](https://github.com/softalpha0/Forklore/actions/runs/52457669451) |
| [52672243177](https://github.com/softalpha0/Forklore/actions/runs/52672243177) | 2 of 4 upgrades of the live demo | virtax does not go from 0.1.25 to 0.1.27 on a single server while machines run there. It said so and changed nothing. With the machines stopped first, both upgrades went well |
| [52674447538](https://github.com/softalpha0/Forklore/actions/runs/52674447538) | 1 of 4 upgrades of the live demo | The test was wrong. The machine that was to stand in the way of the upgrade had ended by itself, so nothing was refused |

## The feasibility checks

virtax 0.1.25 on GitHub's `ubuntu-24.04` runners, 28 December 2026. Every saved run, including the failed ones, is in [`evidence/`](../evidence/).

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
- So check 2 failed as it was written. virtax's generation id was different in all 1,500 copies, and it is part of every record now. The raw records behind the two pairs are in [`evidence/run-52394409322/keep/`](../evidence/run-52394409322/keep/round-05-raw.csv).

Runs: [1](https://github.com/softalpha0/Forklore/actions/runs/52386553354), [2](https://github.com/softalpha0/Forklore/actions/runs/52387936600), [3](https://github.com/softalpha0/Forklore/actions/runs/52389076267), [4](https://github.com/softalpha0/Forklore/actions/runs/52390550674), [5](https://github.com/softalpha0/Forklore/actions/runs/52391649736), and [the check of the full hash](https://github.com/softalpha0/Forklore/actions/runs/52392682769). Runs 1 to 4 each have failed jobs. Most were image downloads; one in run 1 was a mistake in the test script.

To total the saved runs: `python3 -B gates/scripts/report.py 52387936600 52389076267 52390550674 52391649736`
