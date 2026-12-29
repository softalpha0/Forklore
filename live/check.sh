#!/usr/bin/env bash
# The first thing to run on a new kind of server: does virtax install, and does one machine copy? It says
# PASSED or FAILED, and needs nothing of Forklore.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=${WORK:-$HOME/virtax}
began=$SECONDS
trap 'echo; echo "FAILED after $((SECONDS - began)) s, at: $step" >&2' ERR

step="looking for kernel modules. This kernel loads none: reboot the machine cold, and run this again"
[ -e /proc/modules ]
step="the tools, and the headers of kernel $(uname -r)"
sudo apt-get update -qq
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq curl dkms jq "linux-headers-$(uname -r)" openssh-server >/dev/null
echo "$(lscpu | sed -n 's/^Model name: *//p'), $(nproc) processors, $(free -g | awk '/^Mem/{print $2}') GiB, kernel $(uname -r)"
step="installing virtax"
"$here/virtax.sh"

VIRTAX_API=$(ip -4 route get 1.1.1.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
VIRTAX_API_KEY=$(cat "$work/.virtax-state/api-key")
export VIRTAX_API VIRTAX_API_KEY
id() { "$@" --json | jq -r .id; }
inside() { vx machine exec --no-terminal "$1" -- sh -c "$2"; }

printf '\n== One machine, and a copy of it\n'
step="fetching an image"
for name in mirror.gcr.io/library/alpine:3.20 docker.io/library/alpine:3.20 public.ecr.aws/docker/library/alpine:3.20; do
    disk=$(id vx disk from-image "$name" --name forklore-check)
    if vx disk wait "$disk"; then break; fi
done
step="starting a machine"
# shellcheck disable=SC2016  # the machine is to work it out, not this shell
one=$(id vx machine create "$disk" --name forklore-check --memory 128M --command /bin/sh --command -c \
    --command 'n=0; while :; do n=$((n + 1)); echo $n > /dev/shm/count; sleep 0.1; done' --wait)
word=$RANDOM$RANDOM
# In memory alone: only a copy of the running machine has it.
inside "$one" "echo $word > /dev/shm/word"
sleep 2
step="taking a point of it"
point=$(id vx machine capture "$one" --name forklore-check)
vx point wait "$point"
step="starting a copy"
copy=$(id vx disk copy "$(vx point get "$point" --json | jq -r '.disks[] | select(.name == "boot").disk')" --name forklore-check)
vx disk wait "$copy"
two=$(id vx machine create "$copy" --point "$point" --name forklore-check-copy --wait)
step="looking into the copy"
[ "$(inside "$two" 'cat /dev/shm/word')" = "$word" ]
first=$(inside "$two" 'cat /dev/shm/count')
sleep 1
second=$(inside "$two" 'cat /dev/shm/count')
echo "the copy has the memory of the first, and its program goes on: $first, then $second"
[ "$first" -ge 10 ]
[ "$second" -gt "$first" ]
[ "$one" != "$two" ]
inside "$one" true

step="cleaning up"
for machine in "$two" "$one"; do
    vx machine stop "$machine" --force --wait >/dev/null
    vx machine remove "$machine" --disks all >/dev/null
done
vx point remove "$point" >/dev/null
echo
echo "PASSED in $((SECONDS - began)) s: virtax runs here, and a running machine was copied."
