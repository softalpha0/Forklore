#!/usr/bin/env bash
# Puts Forklore in an image, in a registry on this runner, and writes the cluster file's blocks to $1.
#   FORKLORE  the static program    WRITER  the test app    HOOKS  on or off
set -euo pipefail
ip=$(ip -4 route get 1.1.1.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
# The registry's own image, from whichever of these answers: one of them can refuse a runner with 429.
for from in mirror.gcr.io/library docker.io/library public.ecr.aws/docker/library; do
    if docker pull -q "$from/registry:2"; then break; fi
done
docker run -d --name registry -p 5000:5000 "$from/registry:2" >/dev/null
for _ in $(seq 50); do curl -sf http://127.0.0.1:5000/v2/ >/dev/null && break; sleep 0.2; done
build=$(mktemp -d)
cp "$FORKLORE" "$build/forklore"
printf 'FROM scratch\nCOPY forklore /bin/forklore\nENTRYPOINT ["/bin/forklore"]\n' > "$build/Dockerfile"
docker build -q -t 127.0.0.1:5000/forklore:test "$build" >/dev/null
docker push -q 127.0.0.1:5000/forklore:test
cp "$WRITER" "$build/writer"
printf 'FROM scratch\nCOPY writer /bin/writer\nENTRYPOINT ["/bin/writer"]\n' > "$build/Dockerfile"
docker build -q -t 127.0.0.1:5000/writer:test "$build" >/dev/null
docker push -q 127.0.0.1:5000/writer:test
hooks='[]'
[ "$HOOKS" = off ] || hooks='["before-capture", "after-start-from-point", "after-wake"]'
cat > "$1" <<T

[[cluster.host_services]]
name = "forklore-collector"
at = "10.64.255.250"
image = "$ip:5000/forklore:test"
command = ["/bin/forklore", "collector"]

[[cluster.guest_services]]
name = "forklore"
image = "$ip:5000/forklore:test"
command = ["/bin/forklore", "agent"]
hooks = $hooks

# For the tests alone: holds the agent still when it is told to.
[[cluster.guest_services]]
name = "hold"
image = "$ip:5000/writer:test"
command = ["/bin/writer", "hold"]
hooks = []
T
