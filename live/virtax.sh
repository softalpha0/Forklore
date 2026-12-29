#!/usr/bin/env bash
# Installs virtax on this one server, or brings it to what is asked of it now.
#   live/virtax.sh [FILE]   FILE has further blocks for the cluster file: Forklore's services
#
#   POOL  how much of the disk virtax gets for machines (16GiB). It wants 20 GiB free beside that
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
work=${WORK:-$HOME/virtax}
version=$(tr -d '[:space:]' < "$repo/gates/virtax.version")
releases=https://storage.googleapis.com/virtax-releases
ip=$(ip -4 route get 1.1.1.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
card=$(ip -4 route get 1.1.1.1 | sed -n 's/.* dev \([^ ]*\).*/\1/p')
[ -e /dev/kvm ] || { echo "there is no /dev/kvm: this server has no nested virtualization" >&2; exit 1; }
blocks=${1:+$(cat "$1")}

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
if [ ! -x bin/virtax-install ]; then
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
