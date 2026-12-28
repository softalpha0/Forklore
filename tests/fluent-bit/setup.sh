#!/usr/bin/env bash
# Makes the machines' image, puts it in a registry on this runner, and makes the central Fluent Bit,
# which the driver starts.
#   WRITER  the test app    OUT  where the central one writes
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
for from in mirror.gcr.io/library docker.io/library public.ecr.aws/docker/library; do
    if docker pull -q "$from/registry:2"; then break; fi
done
docker run -d --name registry -p 5000:5000 "$from/registry:2" >/dev/null
for _ in $(seq 50); do curl -sf http://127.0.0.1:5000/v2/ >/dev/null && break; sleep 0.2; done
build=$(mktemp -d)
cp "$here/Dockerfile" "$here/agent.yaml" "$WRITER" "$build"
docker build -q -t 127.0.0.1:5000/fluent-bit:test "$build" >/dev/null
docker push -q 127.0.0.1:5000/fluent-bit:test
mkdir -p "$OUT/central"
docker create --name central --network host -v "$here/central.yaml:/central.yaml:ro" -v "$OUT/central:/data" \
    "$(sed -n 's/^FROM \(.*fluent-bit.*\)/\1/p' "$here/Dockerfile")" /fluent-bit/bin/fluent-bit -c /central.yaml
docker run --rm "$(sed -n 's/^FROM \(.*fluent-bit.*\)/\1/p' "$here/Dockerfile")" --version | tee "$OUT/version.txt"
