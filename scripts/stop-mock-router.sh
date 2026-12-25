#!/bin/sh
# Stops the pretend router started by scripts/start-mock-router.sh.
. "$(dirname "$0")/common.sh"
stop_pidfile "$RUN_DIR/mock-router.pid" "the pretend router"
