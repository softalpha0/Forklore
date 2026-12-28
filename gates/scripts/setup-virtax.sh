#!/usr/bin/env bash
# Installs one pinned virtax release on this GitHub-hosted runner, as a one-host cluster.
# Everything it writes goes to $WORK, outside the repository.
#   WORK      where the cluster file, its keys and the logs go
#   SERVICES  optional file of [[cluster.host_services]] / [[cluster.guest_services]] blocks
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
version=$(tr -d '[:space:]' < "$here/../virtax.version")
releases=https://storage.googleapis.com/virtax-releases
: "${WORK:?set WORK to a directory outside the repository}"
mkdir -p "$WORK/bin" "$WORK/logs"
cd "$WORK"

ip=$(ip -4 route get 1.1.1.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
card=$(ip -4 route get 1.1.1.1 | sed -n 's/.* dev \([^ ]*\).*/\1/p')

{
    echo "virtax $version"
    echo "kernel $(uname -r)"
    echo "image ${ImageOS:-?} ${ImageVersion:-?}"
    echo "address $ip on $card"
    echo "cpus $(nproc)  $(sed -n 's/^model name.*: //p' /proc/cpuinfo | head -1)"
    grep -E 'MemTotal|MemAvailable' /proc/meminfo
    ls -l /dev/kvm || true
    grep -E 'CONFIG_MAPPING_DIRTY_HELPERS|CONFIG_CC_VERSION_TEXT' "/boot/config-$(uname -r)" || true
    df -h / /mnt 2>/dev/null || true
} | tee logs/host.txt

# The worker wants 20 GiB free beside its pool file. Runners differ: drop toolchains only where that is needed.
if [ "$(df --output=avail -BG / | tail -1 | tr -dc 0-9)" -lt 60 ]; then
    sudo rm -rf /usr/share/dotnet /usr/local/lib/android /opt/ghc /usr/local/.ghcup /opt/hostedtoolcache/CodeQL /usr/share/swift
    df -h / | tee -a logs/host.txt
fi

# The installer reaches its hosts over ssh, this one included.
sudo apt-get update -qq
sudo apt-get install -y -qq openssh-server jq >/dev/null
sudo systemctl start ssh
mkdir -p ~/.ssh && chmod 700 ~/.ssh
[ -f ~/.ssh/id_ed25519 ] || ssh-keygen -q -t ed25519 -N '' -f ~/.ssh/id_ed25519
cat ~/.ssh/id_ed25519.pub >> ~/.ssh/authorized_keys
chmod 600 ~/.ssh/authorized_keys
ssh-keyscan -H "$ip" >> ~/.ssh/known_hosts 2>/dev/null
ssh -o BatchMode=yes "$USER@$ip" 'sudo -n true'

curl -fsSL --retry 3 "$releases/install-virtax-install.sh" | VIRTAX_VERSION=$version VIRTAX_INSTALL_DIR=$WORK/bin sh
curl -fsSL --retry 3 "$releases/install-vx.sh" | VIRTAX_VERSION=$version VIRTAX_INSTALL_DIR=$WORK/bin sh

cat > cluster.toml <<T
[release]
url = "$releases"
version = "$version"

[cluster]
ssh = "$USER@$ip"
at = "$ip"
name_servers = ["1.1.1.1", "8.8.8.8"]

[[cluster.ranges]]
name = "ports"
use = "ports"
blocks = ["$ip/32"]
only = [{ from = 30000, to = 32767 }]

[cluster.worker]
outside = "$card"

[[control]]
name = "ctl-0"

[[worker]]
name = "worker-0"

[worker.storage.pools.local]
file = "/var/lib/virtax/pool.img"
size = "${POOL:-24GiB}"

[[ingress]]
name = "ingress-0"
addresses = ["$ip"]
T
[ -z "${SERVICES:-}" ] || cat "$SERVICES" >> cluster.toml

started=$SECONDS
bin/virtax-install up cluster.toml 2>&1 | tee logs/virtax-install.txt
echo "virtax-install up took $((SECONDS - started)) s" | tee -a logs/host.txt
