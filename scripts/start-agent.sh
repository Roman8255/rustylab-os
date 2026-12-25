#!/bin/sh
# Starts the router agent (web console) in the background on this computer.
#   scripts/start-agent.sh                     http://127.0.0.1:4180, no password needed (this computer only)
#   scripts/start-agent.sh 0.0.0.0:4180 'pw'   reachable on the network, password required
# Stop it with scripts/stop-agent.sh. Log: .run/agent.log
. "$(dirname "$0")/common.sh"
PIDFILE="$RUN_DIR/agent.pid"
LISTEN="${1:-127.0.0.1:4180}"
PASSWORD="${2:-${RUSTYLAB_PASSWORD:-}}"

if is_ours "$PIDFILE"; then
  echo "The agent is already running (pid $(cat "$PIDFILE")). Use scripts/stop-agent.sh first."
  exit 0
fi
[ -x "$AGENT_BIN" ] || build_agent
case "$LISTEN" in
  127.0.0.1:*|localhost:*|\[::1\]:*) ;;
  *) [ -n "$PASSWORD" ] || { echo "Listening on the network needs a password: scripts/start-agent.sh $LISTEN 'password'" >&2; exit 1; } ;;
esac

RUSTYLAB_PASSWORD="$PASSWORD" nohup "$AGENT_BIN" --serve --listen "$LISTEN" >"$RUN_DIR/agent.log" 2>&1 &
echo $! >"$PIDFILE"
sleep 1
if is_ours "$PIDFILE"; then
  echo "Agent running (pid $(cat "$PIDFILE")). Open http://$LISTEN/"
else
  echo "The agent did not start:" >&2
  cat "$RUN_DIR/agent.log" >&2
  rm -f "$PIDFILE"
  exit 1
fi
