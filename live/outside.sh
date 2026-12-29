#!/usr/bin/env bash
# Looks at the live demo as anyone on the internet can: live/outside.sh https://NAME.boxd.sh
# The page has to be there, to read only, and nothing else may answer.
set -euo pipefail
url=${1%/}
fail() { echo "WRONG: $*" >&2; exit 1; }
code() { curl -sk -m 10 -o /dev/null -w '%{http_code}' "$@" || true; }

page=$(curl -fsSk -m 30 "$url/")
grep -qF 'on this server wrote it until' <<<"$page" || fail "this is not the live page"
grep -qiE 'api[-_]key|VIRTAX_API' <<<"$page" && fail "the page has something of the key"
for method in POST PUT DELETE; do
    [ "$(code -X $method "$url/")" = 405 ] || fail "$method was not refused"
done
for path in store.db .env ../forklore/store.db front view/1/all v2/ v2/_catalog; do
    [ "$(code --path-as-is "$url/$path")" = 404 ] || fail "/$path was answered"
done
if [[ $url == https://* ]]; then
    host=${url#https://}
    # virtax's API and console, and the registry.
    for port in 7400 7480 5001; do
        for kind in http https; do
            [ "$(code "$kind://$host:$port/")" = 000 ] || fail "port $port is open to the internet"
        done
    done
fi
echo "ok: the page is there to read, and nothing else is"
