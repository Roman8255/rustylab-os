#!/bin/sh
# Stops the router agent started by scripts/start-agent.sh.
. "$(dirname "$0")/common.sh"
stop_pidfile "$RUN_DIR/agent.pid" "the agent"
