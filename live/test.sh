#!/usr/bin/env bash
# Holds the live demo on this computer to what it promises: after each story the page is a new one,
# nothing of the one before is left, only the page can be reached from outside, and only to read.
set -euo pipefail
site=${SITE:-localhost}
ip=$(ip -4 route get 1.1.1.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
# At the address the internet's traffic comes in by.
get() { curl -sk --resolve "$site:443:$ip" --resolve "$site:80:$ip" "$@"; }
page() { get -fS "https://$site/"; }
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

for method in POST PUT DELETE; do
    code=$(get -o /dev/null -w '%{http_code}' -X $method "https://$site/")
    [ "$code" = 405 ] || fail "$method was answered with $code"
done
for path in store.db .env ../forklore/store.db front view/1/all; do
    code=$(get --path-as-is -o /dev/null -w '%{http_code}' "https://$site/$path")
    [ "$code" = 404 ] || fail "/$path was answered with $code"
done
code=$(get -o /dev/null -w '%{http_code}' "http://$site/")
[ "$code" = 308 ] || fail "http was answered with $code"
grep -qiE 'api[-_]key|VIRTAX_API' <<<"$(page)" && fail "the page has something of the key"
for port in 80 443; do
    grep -q caddy <<<"$(sudo ss -Hltnp "src $ip:$port")" || fail "port $port is not the web server's"
done
echo "ok"
