#!/bin/sh
# Docker shortcuts (Docker Desktop must be running).
#   scripts/docker.sh test     run the tests in a container
#   scripts/docker.sh shot     start the app in a virtual screen against a pretend router -> out/shot.png
#   scripts/docker.sh agent    router agent web console on http://localhost:4180 (password: demo)
#   scripts/docker.sh mock     pretend OpenWrt router on port 8080
#   scripts/docker.sh real     a real OpenWrt system image + the app against it (downloads packages)
#   scripts/docker.sh down     stop and remove everything this project started
. "$(dirname "$0")/common.sh"
need docker "Install Docker Desktop and start it."
case "${1:-}" in
  test)  exec docker compose --profile test run --rm --build test ;;
  shot)  mkdir -p out; exec docker compose --profile shot run --rm --build app-shot ;;
  agent) exec docker compose --profile agent up --build agent-demo ;;
  mock)  exec docker compose up --build mock-openwrt ;;
  real)  mkdir -p out; docker compose --profile real up -d --build openwrt && exec docker compose --profile real run --rm --build app-shot-real ;;
  down)  exec docker compose --profile test --profile shot --profile agent --profile real --profile e2e down ;;
  *) echo "Usage: scripts/docker.sh test|shot|agent|mock|real|down" >&2; exit 2 ;;
esac
