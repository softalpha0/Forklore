#!/usr/bin/env bash
# Runs install.sh once more on a server that has the live demo. Until the new page is due, the web server
# has to stay as it is: install.sh stops it only on a server that has no demo yet.
set -euo pipefail
ip=$(ip -4 route get 1.1.1.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
url=http://$ip:${PORT:-8000}
process() { systemctl show -p MainPID --value caddy; }

before=$(process)
[ "$before" != 0 ] || { echo "WRONG: the web server does not run" >&2; exit 1; }
"$(dirname "$0")/install.sh" 2>&1 | {
    looking=yes program=no wrong=no
    while IFS= read -r line; do
        printf '%s\n' "$line"
        # From here on install.sh gives it the new page and starts it anew.
        if [ "$line" = "== A place for the store" ]; then looking=no; fi
        if [ $looking = no ] || [[ $line != "== "* ]]; then continue; fi
        if [ "$line" = "== The program" ]; then program=yes; fi
        now=$(process)
        if [ "$now" != "$before" ] || ! curl -fsS -o /dev/null "$url/"; then
            echo "WRONG: at \"$line\" the web server was stopped or does not answer: process $before before, $now now" >&2
            wrong=yes
        fi
    done
    if [ $program = no ]; then echo "WRONG: install.sh did not come to its program" >&2; wrong=yes; fi
    [ $wrong = no ]
}
curl -fsS -o /dev/null "$url/"
echo "ok: a second install leaves the web server alone until the new page is due"
