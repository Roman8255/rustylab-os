#!/bin/sh
# Builds the static router agent in Docker -> dist/rustylab-os
#   scripts/package-router.sh                                   x86-64 routers
#   scripts/package-router.sh aarch64-unknown-linux-musl [folder]   ARM routers, other output folder
# For OpenWrt packages use scripts/package-openwrt.sh; to install: scripts/deploy-router.sh
. "$(dirname "$0")/common.sh"
need docker "Install Docker Desktop and start it."
TARGET="${1:-x86_64-unknown-linux-musl}"
OUT="${2:-dist}"
mkdir -p "$OUT"
docker build -f docker/package.Dockerfile --target program --build-arg "TARGET=$TARGET" -o "$OUT" .
echo "Built $OUT/rustylab-os for $TARGET ($(du -h "$OUT/rustylab-os" | cut -f1))"
