#!/bin/sh
# Builds the program.
#   scripts/build.sh          window app + router agent
#   scripts/build.sh app      window app only        -> target/release/rustylab-os
#   scripts/build.sh agent    router agent only      -> target-agent/agent/rustylab-os
. "$(dirname "$0")/common.sh"
need_cargo
what="${1:-all}"
case "$what" in
  app|all)   cargo build --release; echo "Window app: $APP_BIN" ;;
esac
case "$what" in
  agent|all) build_agent; echo "Router agent: $AGENT_BIN ($(du -h "$AGENT_BIN" | cut -f1))" ;;
  app) ;;
  *) echo "Usage: scripts/build.sh [app|agent|all]" >&2; exit 2 ;;
esac
