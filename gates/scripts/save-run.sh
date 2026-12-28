#!/usr/bin/env bash
# Saves one workflow run under evidence/: every job's whole log, and the result tables it printed.
# usage: gates/scripts/save-run.sh RUN_ID
set -euo pipefail
repo=softalpha0/forklore run=$1
cd "$(dirname "$0")/../.."
to=evidence/run-$run
mkdir -p "$to"
gh api "repos/$repo/actions/runs/$run/jobs?per_page=100" \
    --jq '.jobs[] | [.name, .conclusion, .id, .started_at, .completed_at, .html_url] | @tsv' > "$to/jobs.tsv"
while IFS=$'\t' read -r name _ id _; do
    mkdir -p "$to/$name"
    gh api "repos/$repo/actions/jobs/$id/logs" > "$to/$name/job.log"
    sed 's/^[0-9T:.-]*Z //' "$to/$name/job.log" |
        awk -v to="$to/$name" '/^----- begin /{file = to "/" $3; next} /^----- end /{file = ""; next} file{print > file}'
    gzip -9nf "$to/$name/job.log"
done < "$to/jobs.tsv"
