#!/usr/bin/env bash
# Installs virtax on this one server, or brings it to what is asked of it now.
#   live/virtax.sh [FILE]   FILE has further blocks for the cluster file: Forklore's services
#
#   POOL  how much of the disk virtax gets for machines (16GiB). It wants 20 GiB free beside that
set -euo pipefail
trap 'echo "${0##*/} stopped at line $LINENO" >&2' ERR
repo=$(cd "$(dirname "$0")/.." && pwd)
work=${WORK:-$HOME/virtax}
version=$(tr -d '[:space:]' < "$repo/gates/virtax.version")
releases=https://storage.googleapis.com/virtax-releases
ip=$(ip -4 route get 1.1.1.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
card=$(ip -4 route get 1.1.1.1 | sed -n 's/.* dev \([^ ]*\).*/\1/p')
[ -e /dev/kvm ] || { echo "there is no /dev/kvm: this server has no nested virtualization" >&2; exit 1; }
blocks=${1:+$(cat "$1")}

# The block virtax gives its machines addresses from. It must not hold anything this server has to reach,
# and it has to hold the collector's 10.64.255.250. virtax's own is 10.64.0.0/10, but a server on boxd is
# at an address in its upper half.
machines=10.64.0.0/11
number() { local IFS=.; read -r a b c d <<<"${1%/*}"; echo $(((a << 24) + (b << 16) + (c << 8) + d)); }
meets() {
    local one=32 two=32
    [[ $1 != */* ]] || one=${1#*/}
    [[ $2 != */* ]] || two=${2#*/}
    local rest=$((32 - (one < two ? one : two)))
    (($(number "$1") >> rest == $(number "$2") >> rest))
}
# What virtax itself put here, in a run before, is left out. The last file has the DNS servers behind 127.0.0.53,
# and is there only with systemd-resolved: a machine of boxd does without.
in_use() {
    ip -o -4 addr show | awk '$2 !~ /^(virtax|vx)/ {print $4, "its own address on " $2}'
    ip -4 route show table all | awk '{
        to = ""; via = ""; card = ""
        for (i = 1; i <= NF; i++) {
            if (to == "" && $i ~ /^(default|[0-9.]+(\/[0-9]+)?)$/) to = $i
            if ($i == "via") via = $(i + 1)
            if ($i == "dev") card = $(i + 1)
        }
        if (card ~ /^(virtax|vx)/) next
        if (to != "default" && to != "") print to, "a route on " card
        if (via ~ /^[0-9.]+$/) print via, "a gateway on " card
    }'
    { cat /etc/resolv.conf /run/systemd/resolve/resolv.conf 2>/dev/null || true; } |
        awk '$1 == "nameserver" && $2 ~ /^[0-9.]+$/ {print $2, "a DNS server"}'
}
met=$(in_use | sort -u | while read -r what why; do if meets "$machines" "$what"; then echo "  $what, $why"; fi; done)
if [ -n "$met" ]; then
    printf '%s\n' "virtax would give its machines addresses from $machines, but this server uses some of them:" "$met" \
        "Nothing was installed. Forklore's collector is at 10.64.255.250, so another block does not do." >&2
    exit 1
fi

# The installer reaches this server over ssh. On a machine of boxd ssh.socket is masked and ssh.service is
# off, so nothing listens there.
ssh_answers() (
    exec 3<>/dev/tcp/127.0.0.1/22 && read -r -t 3 line <&3 && [[ $line == SSH-* ]]
) 2>/dev/null
if ! ssh_answers; then
    echo "Nothing answers on port 22: turning ssh on"
    # Each may fail for a reason that the last line of ssh's own log says better.
    sudo ssh-keygen -A >/dev/null || true
    sudo install -d -m 755 /run/sshd
    sudo systemctl unmask ssh.socket ssh.service || true
    sudo systemctl enable --now ssh || true
    for _ in $(seq 30); do if ssh_answers; then break; fi; sleep 1; done
    if ! ssh_answers; then
        echo "ssh does not answer on port 22 of this server, 30 s after it was turned on. virtax's installer needs it, so nothing was installed. What ssh said last:" >&2
        sudo journalctl -u ssh --no-pager -n 5 -o cat >&2 || true
        exit 1
    fi
fi

printf '\n== virtax %s\n' "$version"
mkdir -p "$work/bin" ~/.ssh && chmod 700 "$work" ~/.ssh && cd "$work"
# The installer reaches the server over ssh, from the server itself. This key opens nothing else.
[ -f ssh-key ] || ssh-keygen -q -t ed25519 -N '' -C virtax-install -f ssh-key
grep -qF "$(cut -d' ' -f2 ssh-key.pub)" ~/.ssh/authorized_keys 2>/dev/null ||
    echo "from=\"127.0.0.1\" $(cat ssh-key.pub)" >> ~/.ssh/authorized_keys
grep -q '^Host virtax-itself$' ~/.ssh/config 2>/dev/null || cat >> ~/.ssh/config <<T
Host virtax-itself
    HostName 127.0.0.1
    User $(id -un)
    IdentityFile $work/ssh-key
    IdentitiesOnly yes
    StrictHostKeyChecking accept-new
T
chmod 600 ~/.ssh/authorized_keys ~/.ssh/config
ssh -o BatchMode=yes virtax-itself 'sudo -n true'

# virtax takes a single server to another release only while no machine runs on it. So the demo's own
# are stopped here, and the next story makes new ones. Machines that are not the demo's are left alone:
# then virtax-install says that they run, and changes nothing.
installed=$(dpkg-query -W -f '${Version}' virtax-host-dkms 2>/dev/null || true)
if [ -n "$installed" ] && [ "$installed" != "$version" ] && [ -f .virtax-state/api-key ]; then
    echo "virtax $installed is here: the demo's machines are stopped before the upgrade"
    if systemctl is-active -q forklore-story.timer; then
        # Whether the upgrade goes well or not, the stories go on.
        trap 'sudo systemctl start forklore-story.timer' EXIT
        sudo systemctl stop forklore-story.timer
    fi
    for _ in $(seq 300); do
        if [ "$(systemctl is-active forklore-story.service)" != activating ]; then break; fi
        sleep 1
    done
    ask() { VIRTAX_API=$ip VIRTAX_API_KEY=$(cat .virtax-state/api-key) vx "$@"; }
    # After a start of the server virtax may need a moment.
    for _ in $(seq 60); do if ask network list --json >/dev/null 2>&1; then break; fi; sleep 2; done
    networks=$(ask network list --json) || {
        echo "virtax $installed does not answer, so its machines cannot be stopped. Nothing was upgraded." >&2
        exit 1
    }
    # The things of a list, whatever the list is called in the answer.
    list='if type == "array" then . else first(.[] | arrays) end | .[]'
    for network in $(jq -r "$list"' | select(.name == "forklore-live").id' <<<"$networks"); do
        there=$(ask machine list --network "$network" --json)
        for machine in $(jq -r "$list | .id" <<<"$there"); do
            ask machine stop "$machine" --force --wait
        done
    done
fi

# The installer and vx of the same release.
if [ ! -x bin/virtax-install ] || [[ "$(/usr/local/bin/vx version 2>/dev/null)" != "vx $version,"* ]]; then
    curl -fsSL --retry 3 "$releases/install-virtax-install.sh" | VIRTAX_VERSION=$version VIRTAX_INSTALL_DIR=$work/bin sh
    curl -fsSL --retry 3 "$releases/install-vx.sh" | VIRTAX_VERSION=$version VIRTAX_INSTALL_DIR=$work/bin sh
    sudo install -m 755 bin/vx /usr/local/bin/vx
fi

# No ingress node: it would take ports 80 and 443 of this address, and here the page has them. So
# nobody reaches the machines from the internet either.
cat > cluster.toml <<T
[release]
url = "$releases"
version = "$version"

[cluster]
ssh = "virtax-itself"
at = "$ip"
addresses = "$machines"

[cluster.worker]
outside = "$card"

[[control]]
name = "ctl-0"

[[worker]]
name = "worker-0"

[worker.storage.pools.local]
file = "/var/lib/virtax/pool.img"
size = "${POOL:-16GiB}"

$blocks
T
bin/virtax-install up cluster.toml
