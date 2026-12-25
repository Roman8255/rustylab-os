#!/bin/sh
# Stops background programs and removes build output (target, target-agent, dist, out, shots, .run).
. "$(dirname "$0")/common.sh"
"$ROOT/scripts/stop-agent.sh" || true
"$ROOT/scripts/stop-mock-router.sh" || true
for d in target target-agent dist out shots; do
  [ -d "$ROOT/$d" ] && rm -rf "$ROOT/${d:?}" && echo "Removed $d"
done
rm -rf "${RUN_DIR:?}"
echo "Clean."
