#!/bin/sh
# Docker shortcuts (Docker Desktop must be running).
#   scripts/docker.sh test     run the tests in a container
#   scripts/docker.sh shot     start the app in a virtual screen against a pretend router -> out/shot.png
#   scripts/docker.sh agent    router agent web console on http://localhost:4180 (password: demo)
#   scripts/docker.sh openwrt  OpenWrt with the router agent inside: http://localhost:4180 (password: demo)
#   scripts/docker.sh mock     pretend OpenWrt router on port 8080
#   scripts/docker.sh real     a real OpenWrt system image + the app against it (downloads packages)
#   scripts/docker.sh down     stop and remove everything this project started
. "$(dirname "$0")/common.sh"
need docker "Install Docker Desktop and start it."
case "${1:-}" in
  test)  exec docker compose --profile test run --rm --build test ;;
  shot)  mkdir -p out; exec docker compose --profile shot run --rm --build app-shot ;;
  agent) exec docker compose --profile agent up --build agent-demo ;;
  openwrt)
    case "$(uname -m)" in
      arm64|aarch64) export OPENWRT_ROOTFS=aarch64_generic-23.05.5 OPENWRT_PLATFORM=linux/arm64 OPENWRT_ROOTFS_PLATFORM=linux/aarch64_generic ;;
    esac
    docker compose --profile router up -d --build openwrt-agent
    echo "Router agent:  http://localhost:4180/  (user: anything, password: ${RUSTYLAB_PASSWORD:-demo})"
    echo "Window app:    RUSTYLAB_OPENWRT_URL=http://127.0.0.1:8081 RUSTYLAB_OPENWRT_PASS=rustylab cargo run" ;;
  mock)  exec docker compose up --build mock-openwrt ;;
  real)  mkdir -p out; docker compose --profile real up -d --build openwrt && exec docker compose --profile real run --rm --build app-shot-real ;;
  down)  exec docker compose --profile test --profile shot --profile agent --profile router --profile real --profile e2e down ;;
  *) echo "Usage: scripts/docker.sh test|shot|agent|openwrt|mock|real|down" >&2; exit 2 ;;
esac
