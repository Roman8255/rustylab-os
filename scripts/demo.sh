#!/bin/sh
# One command to see everything working: starts a pretend router, opens the window app
# connected to it, and stops the pretend router again when you close the window.
. "$(dirname "$0")/common.sh"
need_cargo
PORT="${1:-8080}"
"$ROOT/scripts/start-mock-router.sh" "$PORT"
trap '"$ROOT/scripts/stop-mock-router.sh"' EXIT INT TERM
cargo run --release -- --openwrt-url "http://127.0.0.1:$PORT" --openwrt-user root --openwrt-pass rustylab
