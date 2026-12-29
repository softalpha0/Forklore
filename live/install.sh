#!/usr/bin/env bash
# Makes a spare server the live demo: virtax 0.1.25, Forklore, a small story every few minutes, and a
# public page of it to read. Run it in the repository, as a user who may use sudo without a password:
#
#   live/install.sh
#
# It can be run again. virtax has no uninstall command: use a server that has nothing else on it.
#
#   SITE  the page's name, which has to lead to this server. Left out, on Google Cloud: ADDRESS.sslip.io
#   POOL  how much of the disk virtax gets for machines (40GiB)
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
work=${WORK:-$HOME/virtax}
version=$(tr -d '[:space:]' < "$repo/gates/virtax.version")
releases=https://storage.googleapis.com/virtax-releases
ip=$(ip -4 route get 1.1.1.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
card=$(ip -4 route get 1.1.1.1 | sed -n 's/.* dev \([^ ]*\).*/\1/p')
say() { printf '\n== %s\n' "$*"; }

if [ -z "${SITE:-}" ]; then
    outside=$(curl -fsS -m 5 -H 'Metadata-Flavor: Google' \
        http://metadata.google.internal/computeMetadata/v1/instance/network-interfaces/0/access-configs/0/external-ip) ||
        { echo "say the page's name: SITE=forklore.example.com live/install.sh" >&2; exit 1; }
    SITE=${outside//./-}.sslip.io
fi
[ -e /dev/kvm ] || { echo "there is no /dev/kvm: the server was made without nested virtualization" >&2; exit 1; }

say "Tools"
sudo apt-get update -qq
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq \
    caddy curl gcc jq musl-tools openssh-server python3 $(command -v docker >/dev/null || echo docker.io) >/dev/null
# Its default page would take the ports before our own is there.
[ -e /etc/forklore/live.env ] || sudo systemctl stop caddy
if ! command -v cargo >/dev/null && [ ! -x ~/.cargo/bin/cargo ]; then
    curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal
fi
export PATH=$HOME/.cargo/bin:$PATH

say "Forklore"
rustup target add x86_64-unknown-linux-musl
(cd "$repo" && cargo build --release --locked --target x86_64-unknown-linux-musl -p forklore)
program=$repo/target/x86_64-unknown-linux-musl/release/forklore
sudo install -m 755 "$program" /usr/local/bin/forklore

say "A registry for its image, which only this server's own network reaches"
if ! sudo docker inspect registry >/dev/null 2>&1; then
    for from in mirror.gcr.io/library docker.io/library public.ecr.aws/docker/library; do
        if sudo docker pull -q "$from/registry:2"; then break; fi
    done
    sudo docker run -d --name registry --restart always -p "127.0.0.1:5000:5000" -p "$ip:5000:5000" "$from/registry:2" >/dev/null
fi
until curl -sf "http://$ip:5000/v2/" >/dev/null; do sleep 0.5; done
# Named by what is in it, so that virtax sees when it is another one.
tag=$(sha256sum "$program" | cut -c1-12)
build=$(mktemp -d)
cp "$program" "$build/forklore"
printf 'FROM scratch\nCOPY forklore /bin/forklore\nENTRYPOINT ["/bin/forklore"]\n' > "$build/Dockerfile"
# Docker sends to a registry without TLS only at an address of this computer alone.
sudo docker build -q -t "127.0.0.1:5000/forklore:$tag" "$build" >/dev/null
sudo docker push -q "127.0.0.1:5000/forklore:$tag" >/dev/null
rm -r "$build"

say "virtax $version"
mkdir -p "$work/bin" ~/.ssh && chmod 700 "$work" ~/.ssh && cd "$work"
# The installer reaches the server over ssh, from the server itself. This key opens nothing else.
[ -f ssh-key ] || ssh-keygen -q -t ed25519 -N '' -C virtax-install -f ssh-key
grep -qF "$(cut -d' ' -f2 ssh-key.pub)" ~/.ssh/authorized_keys 2>/dev/null ||
    echo "from=\"$ip\" $(cat ssh-key.pub)" >> ~/.ssh/authorized_keys
grep -q '^Host virtax-itself$' ~/.ssh/config 2>/dev/null || cat >> ~/.ssh/config <<T
Host virtax-itself
    HostName $ip
    User $USER
    IdentityFile $work/ssh-key
    IdentitiesOnly yes
    StrictHostKeyChecking accept-new
T
chmod 600 ~/.ssh/authorized_keys ~/.ssh/config
ssh -o BatchMode=yes virtax-itself 'sudo -n true'
curl -fsSL --retry 3 "$releases/install-virtax-install.sh" | VIRTAX_VERSION=$version VIRTAX_INSTALL_DIR=$work/bin sh
curl -fsSL --retry 3 "$releases/install-vx.sh" | VIRTAX_VERSION=$version VIRTAX_INSTALL_DIR=$work/bin sh
sudo install -m 755 bin/vx /usr/local/bin/vx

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
size = "${POOL:-40GiB}"

[[cluster.host_services]]
name = "forklore-collector"
at = "10.64.255.250"
image = "$ip:5000/forklore:$tag"
command = ["/bin/forklore", "collector"]

[[cluster.guest_services]]
name = "forklore"
image = "$ip:5000/forklore:$tag"
command = ["/bin/forklore", "agent"]
hooks = ["before-capture", "after-start-from-point", "after-wake"]
T
bin/virtax-install up cluster.toml

say "A place for the store"
for _ in $(seq 60); do id virtax-forklore-collector >/dev/null 2>&1 && break; sleep 1; done
sudo install -d -m 750 -o virtax-forklore-collector -g virtax-forklore-collector /var/lib/forklore

say "The page"
sudo install -d -m 755 /var/www/forklore /opt/forklore
[ -e /var/www/forklore/index.html ] || sudo install -m 644 "$repo/demo/forklore.html" /var/www/forklore/index.html
sudo install -m 644 "$repo/live/Caddyfile" /etc/caddy/Caddyfile
sudo install -d /etc/systemd/system/caddy.service.d
printf '[Service]\nEnvironment="SITE=%s" "ADDRESS=%s"\n' "$SITE" "$ip" | sudo tee /etc/systemd/system/caddy.service.d/site.conf >/dev/null
sudo systemctl daemon-reload
sudo systemctl enable -q caddy && sudo systemctl restart caddy

say "The story"
sudo install -m 644 "$repo/live/story.py" /opt/forklore/story.py
sudo install -d -m 700 /etc/forklore
sudo install -m 600 /dev/null /etc/forklore/live.env
printf 'VIRTAX_API=%s\nVIRTAX_API_KEY=%s\n' "$ip" "$(cat .virtax-state/api-key)" | sudo tee /etc/forklore/live.env >/dev/null
# The logs of the server itself must not fill the disk either.
sudo install -d /etc/systemd/journald.conf.d
printf '[Journal]\nSystemMaxUse=500M\n' | sudo tee /etc/systemd/journald.conf.d/forklore.conf >/dev/null
sudo systemctl restart systemd-journald
sudo install -m 644 "$repo"/live/forklore-story.{service,timer} /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable -q --now forklore-story.timer
echo "The first story"
sudo systemctl start forklore-story.service ||
    { sudo journalctl -u forklore-story.service --no-pager -n 30; exit 1; }
sudo journalctl -u forklore-story.service --no-pager -n 4 -o cat

say "Done: https://$SITE/"
