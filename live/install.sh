#!/usr/bin/env bash
# Makes a spare server the live demo: virtax 0.1.25, Forklore, a small story every few minutes, and a
# public page of it to read. Run it in the repository, as a user who may use sudo without a password:
#
#   live/install.sh
#
# It can be run again. virtax has no uninstall command: use a server that has nothing else on it.
#
#   PORT  where the page is, as plain HTTP (8000): lead the outside to this port and to no other
set -euo pipefail
trap 'echo "${0##*/} stopped at line $LINENO" >&2' ERR

repo=$(cd "$(dirname "$0")/.." && pwd)
work=${WORK:-$HOME/virtax}
port=${PORT:-8000}
ip=$(ip -4 route get 1.1.1.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
card=$(ip -4 route get 1.1.1.1 | sed -n 's/.* dev \([^ ]*\).*/\1/p')
say() { printf '\n== %s\n' "$*"; }

[ -e /dev/kvm ] || { echo "there is no /dev/kvm: the server was made without nested virtualization" >&2; exit 1; }

"$repo/live/build.sh"

say "Ports that stay closed"
sudo install -d -m 755 /opt/forklore
sed "s/CARD/$card/" "$repo/live/forklore-ports.nft" | sudo tee /opt/forklore/ports.nft >/dev/null
sudo install -m 644 "$repo/live/forklore-ports.service" /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable -q forklore-ports && sudo systemctl restart forklore-ports

# On a new server its default page would take the ports before our own is there. The folder is root's
# alone, so only root can tell whether the file is there.
sudo test -e /etc/forklore/live.env || sudo systemctl stop caddy

say "The program"
program=$repo/target/x86_64-unknown-linux-musl/release/forklore
sudo install -m 755 "$program" /usr/local/bin/forklore

say "A registry for its image, which only this server's own network reaches"
if ! sudo docker inspect registry >/dev/null 2>&1; then
    for from in mirror.gcr.io/library docker.io/library public.ecr.aws/docker/library; do
        if sudo docker pull -q "$from/registry:2"; then break; fi
    done
    sudo docker run -d --name registry --restart always -p "127.0.0.1:5001:5000" -p "$ip:5001:5000" "$from/registry:2" >/dev/null
fi
until curl -sf "http://$ip:5001/v2/" >/dev/null; do sleep 0.5; done
# Named by what is in it, so that virtax sees when it is another one.
tag=$(sha256sum "$program" | cut -c1-12)
build=$(mktemp -d)
cp "$program" "$build/forklore"
printf 'FROM scratch\nCOPY forklore /bin/forklore\nENTRYPOINT ["/bin/forklore"]\n' > "$build/Dockerfile"
# Docker sends to a registry without TLS only at an address of this computer alone.
sudo docker build -q -t "127.0.0.1:5001/forklore:$tag" "$build" >/dev/null
sudo docker push -q "127.0.0.1:5001/forklore:$tag" >/dev/null
rm -r "$build"

services=$(mktemp)
cat > "$services" <<T
[[cluster.host_services]]
name = "forklore-collector"
at = "10.64.255.250"
image = "$ip:5001/forklore:$tag"
command = ["/bin/forklore", "collector"]

[[cluster.guest_services]]
name = "forklore"
image = "$ip:5001/forklore:$tag"
command = ["/bin/forklore", "agent"]
hooks = ["before-capture", "after-start-from-point", "after-wake"]
T
"$repo/live/virtax.sh" "$services"
rm "$services"

say "A place for the store"
for _ in $(seq 60); do id virtax-forklore-collector >/dev/null 2>&1 && break; sleep 1; done
sudo install -d -m 750 -o virtax-forklore-collector -g virtax-forklore-collector /var/lib/forklore

say "The page"
sudo install -d -m 755 /var/www/forklore /opt/forklore
[ -e /var/www/forklore/index.html ] || sudo install -m 644 "$repo/demo/forklore.html" /var/www/forklore/index.html
sudo install -m 644 "$repo/live/Caddyfile" /etc/caddy/Caddyfile
sudo install -d /etc/systemd/system/caddy.service.d
# Ubuntu's caddy is not started again when it ends with an error. Ours is.
printf '[Service]\nEnvironment="PORT=%s" "ADDRESS=%s"\nRestart=on-failure\nRestartSec=5\n' "$port" "$ip" | sudo tee /etc/systemd/system/caddy.service.d/forklore.conf >/dev/null
sudo systemctl daemon-reload
sudo systemctl enable -q caddy && sudo systemctl restart caddy

say "The story"
sudo install -m 644 "$repo/live/story.py" /opt/forklore/story.py
sudo install -d -m 700 /etc/forklore
sudo install -m 600 /dev/null /etc/forklore/live.env
printf 'VIRTAX_API=%s\nVIRTAX_API_KEY=%s\n' "$ip" "$(cat "$work/.virtax-state/api-key")" | sudo tee /etc/forklore/live.env >/dev/null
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

say "Done: http://$ip:$port/, for this server alone until its port $port is led outside"
