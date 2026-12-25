#!/bin/sh
# Runs all automated tests.
#   scripts/test.sh            window app tests + router agent tests
#   scripts/test.sh --docker   the same tests inside Docker (needs Docker running)
. "$(dirname "$0")/common.sh"
if [ "${1:-}" = "--docker" ]; then
  need docker "Install Docker Desktop and start it."
  exec docker compose --profile test run --rm --build test
fi
need_cargo
echo "== window app =="
cargo test
echo "== router agent (no window code) =="
cargo test --no-default-features --target-dir "$AGENT_DIR"
echo "All tests passed."
