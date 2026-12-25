#!/bin/sh
# Builds the static router agent in Docker -> dist/rustylab-os
#   scripts/package-router.sh                                   x86-64 routers
#   scripts/package-router.sh aarch64-unknown-linux-musl        ARM routers
# Then install it:  scripts/deploy-router.sh root@192.168.1.1 'password'
. "$(dirname "$0")/common.sh"
need docker "Install Docker Desktop and start it."
TARGET="${1:-x86_64-unknown-linux-musl}"
mkdir -p dist
docker build -f docker/router.Dockerfile --build-arg "TARGET=$TARGET" -o dist .
echo "Built dist/rustylab-os for $TARGET ($(du -h dist/rustylab-os | cut -f1))"
