#!/bin/sh
# Copies the router agent to an OpenWrt router and starts it there.
#   scripts/deploy-router.sh root@192.168.1.1 'choose-a-password' [dist/rustylab-os]
. "$(dirname "$0")/common.sh"
HOST="${1:?router, e.g. root@192.168.1.1}"
PASS="${2:?password for the web console}"
BIN="${3:-dist/rustylab-os}"
[ -f "$BIN" ] || { echo "No $BIN yet. Build it first: scripts/package-router.sh" >&2; exit 1; }
exec "$ROOT/deploy/openwrt/install.sh" "$HOST" "$BIN" "$PASS"
