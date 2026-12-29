#!/usr/bin/env bash
# Installs what install.sh needs from Ubuntu, and Rust where there is none, and builds Forklore.
set -euo pipefail
trap 'echo "${0##*/} stopped at line $LINENO" >&2' ERR
cd "$(dirname "$0")/.."

echo "== Tools"
sudo apt-get update -qq
# shellcheck disable=SC2046  # no word where Docker is there already
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq \
    build-essential caddy curl jq musl-tools openssh-server python3 $(command -v docker >/dev/null || echo docker.io) >/dev/null
export PATH=$HOME/.cargo/bin:$PATH
command -v cargo >/dev/null || curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal

echo "== Forklore"
rustup target add x86_64-unknown-linux-musl
cargo build --release --locked --target x86_64-unknown-linux-musl -p forklore
