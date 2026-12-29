#!/usr/bin/env bash
# The live demo on boxd, from a computer where the boxd CLI is signed in: one isolated machine called
# forklore, with 2 processors and 8 GB, and nothing else. No sign-in is put on it.
#
#   live/boxd.sh create | check | install | cost | sleep | wake
set -euo pipefail
# In a terminal the CLI asks before it stops or reboots a machine, and whether to connect to a new one.
# With nobody to answer, and with --json, it asks nothing.
exec </dev/null
export MSYS_NO_PATHCONV=1  # Git Bash on Windows would make its own paths of ours
name=forklore
branch=${BRANCH:-live-server}
here=$(cd "$(dirname "$0")" && pwd)
on() { boxd machine exec "$name" --timeout "$1" -- "$2"; }
about() { boxd machine get "$name" --json 2>/dev/null | sed -n "s/^ *\"$1\": *\"\{0,1\}\([^\",]*\).*/\1/p" | head -1; }
running() { for _ in $(seq 60); do if on 10 true >/dev/null 2>&1; then return; fi; sleep 2; done; echo "$name does not answer" >&2; exit 1; }
case ${1:-} in
create)
    # Each step can be done again, so this goes on where it was broken off.
    status=$(about status || true)
    if [ -z "$status" ]; then
        # Without SSH, the page is all that can be reached. This script does not need SSH.
        boxd machine new "$name" --vcpu 2 --isolated --no-ssh --json
    elif [ "$(about isolated), $(about vcpu), $(about ssh)" != "yes, 2, off" ]; then
        echo "There is a machine called $name that this script did not make. It was left as it is." >&2
        exit 1
    else
        echo "$name is there already, and $status. Going on with what is left to do."
        [ "$status" != stopped ] || boxd machine start "$name"
    fi
    running
    # Before anything runs on it, so that boxd does not lead the outside to a port it finds itself.
    boxd machine proxy set-port --vm "$name" --port 8000
    if ! on 10 'test -e /proc/modules'; then
        echo "Its kernel loads no modules yet: a cold reboot"
        boxd machine reboot "$name" --json
        sleep 5
        running
        on 10 'test -e /proc/modules' || { echo "Its kernel still loads no modules" >&2; exit 1; }
    fi
    on 300 "[ -d ~/Forklore ] || { rm -rf ~/Forklore.part &&
        git clone -q --depth 1 -b $branch https://github.com/softalpha0/Forklore.git ~/Forklore.part &&
        mv ~/Forklore.part ~/Forklore; }"
    on 10 'uname -r; nproc; free -g | head -2; ls -l /dev/kvm'
    boxd machine get "$name"
    echo "$name is set up. Next: live/boxd.sh check"
    ;;
check)
    on 7200 'cd ~/Forklore && git pull -q && live/check.sh'
    ;;
install)
    # Not test.sh: it plays stories one after another, and these servers are shared.
    on 7200 'cd ~/Forklore && git pull -q && live/install.sh'
    # A crawler does not wake it when it is hibernated; a person's browser does.
    boxd machine config set "$name" bot-protection sleep_only
    "$here/outside.sh" "https://$(about url)"
    boxd machine proxy list --vm "$name"
    ;;
cost)
    # boxd counts in quarters of an hour, and is up to 25 minutes late.
    quarter=$((900 - $(date +%s) % 900))
    from=$(($(date +%s) + quarter))
    echo "Counting for an hour. The answer comes in $(((quarter + 3600 + 1800) / 60)) minutes."
    sleep $((quarter + 3600 + 1800))
    on 30 'journalctl -u forklore-story.service --since "-2 hours" --no-pager -o cat 2>/dev/null | tail -5' || true
    boxd machine usage "$name" --since "$from" --until $((from + 3600))
    boxd manage billing
    ;;
sleep)
    # Not hibernate: a visit to the page would wake it again.
    boxd machine stop "$name" --json
    boxd machine get "$name"
    ;;
wake)
    boxd machine start "$name"
    running
    on 7200 'cd ~/Forklore && live/install.sh'
    "$here/outside.sh" "https://$(about url)"
    ;;
*)
    sed -n '2,5p' "$0" | cut -c3-
    exit 1
    ;;
esac
