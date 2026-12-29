#!/usr/bin/env bash
# Holds the live demo on this computer to what it promises: after each story the page is a new one,
# nothing of the one before is left, only the page can be reached from outside, and only to read.
set -euo pipefail
ip=$(ip -4 route get 1.1.1.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
url=http://$ip:${PORT:-8000}
page() { curl -fsS "$url/"; }
left() {
    sudo sh -c 'set -a; . /etc/forklore/live.env
        for what in machine point disk; do vx $what list --json | grep -c "\"id\"" || true; done' | tr '\n' ' '
}
fail() { echo "WRONG: $*" >&2; exit 1; }

sudo systemctl stop forklore-story.timer
before=$(page | sha256sum) things=
for story in 1 2 3; do
    sudo systemctl start forklore-story.service || fail "story $story did not end well"
    now=$(page | sha256sum)
    [ "$now" != "$before" ] || fail "story $story left the page as it was"
    before=$now
    text=$(page)
    for words in 'web-2-back' 'release 2.4 started' '"sent":false' 'on this server wrote it until'; do
        grep -qF "$words" <<<"$text" || fail "the page says nothing of: $words"
    done
    echo "after story $story: machines, points and disks: $(left)  store: $(sudo du -sk /var/lib/forklore | cut -f1) KiB  $(df -h --output=used / | tail -1) used  memory free: $(awk '/^MemAvailable/{print int($2 / 1024)}' /proc/meminfo) MiB"
    [ -z "$things" ] || [ "$things" = "$(left)" ] || fail "there is not the same left after each story: $things, then $(left)"
    things=$(left)
done
machine=$(sudo sh -c 'set -a; . /etc/forklore/live.env; vx machine list --json' | grep -o 'mch_[0-9a-f]*' | tail -1)
way=$(sudo sh -c "set -a; . /etc/forklore/live.env
    vx machine exec --no-terminal $machine -- sh -c 'wget -q -T 5 -O /dev/null http://1.1.1.1/ && echo reached || echo no way out'")
grep -q 'no way out' <<<"$way" || fail "a machine reaches the internet"
sudo systemctl start forklore-story.timer

"$(dirname "$0")/outside.sh" "$url"
sudo systemctl kill -s KILL caddy
sleep 1
if page >/dev/null 2>&1; then fail "the web server was not killed"; fi
for _ in $(seq 20); do if page >/dev/null 2>&1; then break; fi; sleep 1; done
page >/dev/null || fail "the web server did not come back by itself"
grep -q 'dport { 5001, 7400, 7480 } drop' <<<"$(sudo nft list table inet forklore_ports)" || fail "virtax's API is not closed to the network"

# What it takes when nothing happens, and during a story: this is what boxd charges for.
used() { awk '/^cpu /{print $2 + $3 + $4 + $7 + $8 + $9}' /proc/stat; }
start=$(used); sleep 60; idle=$(($(used) - start))
start=$(used); sudo systemctl start forklore-story.service; busy=$(($(used) - start))
echo "processor time: $((idle / 100)).$((idle % 100)) s in a quiet minute, $((busy / 100)) s for a story. Memory used: $(free -m | awk '/^Mem/{print $3}') MiB"
echo "ok"
