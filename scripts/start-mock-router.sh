#!/bin/sh
# Starts a pretend OpenWrt router in the background (user root, password rustylab).
# Use it to try the window app without hardware:
#   scripts/start-mock-router.sh [port]       default port 8080
#   scripts/run.sh --openwrt-url http://127.0.0.1:8080 --openwrt-pass rustylab
# Stop it with scripts/stop-mock-router.sh. Log: .run/mock-router.log
. "$(dirname "$0")/common.sh"
PIDFILE="$RUN_DIR/mock-router.pid"
PORT="${1:-8080}"

if is_ours "$PIDFILE"; then
  echo "The pretend router is already running (pid $(cat "$PIDFILE"))."
  exit 0
fi
[ -x "$AGENT_BIN" ] || build_agent
nohup "$AGENT_BIN" --mock-openwrt "$PORT" >"$RUN_DIR/mock-router.log" 2>&1 &
echo $! >"$PIDFILE"
sleep 1
if is_ours "$PIDFILE"; then
  echo "Pretend router running on port $PORT (pid $(cat "$PIDFILE")): user root, password rustylab."
else
  cat "$RUN_DIR/mock-router.log" >&2
  rm -f "$PIDFILE"
  exit 1
fi
