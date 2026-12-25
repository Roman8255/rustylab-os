#!/bin/sh
# Shows what is running in the background.
. "$(dirname "$0")/common.sh"
for item in "agent:the router agent:agent.pid:agent.log" "mock-router:the pretend router:mock-router.pid:mock-router.log"; do
  IFS=: read -r _ name pidfile log <<EOF
$item
EOF
  if is_ours "$RUN_DIR/$pidfile"; then
    echo "$name: running (pid $(cat "$RUN_DIR/$pidfile")), log .run/$log"
  else
    echo "$name: stopped"
  fi
done
