#!/usr/bin/env bash
# Puts the gate program in two images, in a registry on this runner, and writes the cluster file's
# service blocks to $1. The guest service asks for no hooks.
set -euo pipefail
ip=$(ip -4 route get 1.1.1.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
# The registry's own image, from whichever of these answers: one of them can refuse a runner with 429.
for from in mirror.gcr.io/library docker.io/library public.ecr.aws/docker/library; do
    if docker pull -q "$from/registry:2"; then break; fi
done
docker run -d --name registry -p 5000:5000 "$from/registry:2" >/dev/null
for _ in $(seq 50); do curl -sf http://127.0.0.1:5000/v2/ >/dev/null && break; sleep 0.2; done
build=$(mktemp -d)
cp "$GATE" "$build/gate"
for part in guest host; do
    printf 'FROM scratch\nCOPY gate /bin/gate\nENTRYPOINT ["/bin/gate", "%s-service"]\n' "$part" > "$build/Dockerfile"
    docker build -q -t "127.0.0.1:5000/gate-$part:1" "$build" >/dev/null
    docker push -q "127.0.0.1:5000/gate-$part:1"
done
cat > "$1" <<T

[[cluster.host_services]]
name = "gate-host"
at = "10.64.255.250"
image = "$ip:5000/gate-host:1"
command = ["/bin/gate", "host-service"]

[[cluster.guest_services]]
name = "gate-guest"
image = "$ip:5000/gate-guest:1"
command = ["/bin/gate", "guest-service"]
hooks = []
T
