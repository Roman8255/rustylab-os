#!/bin/sh
# Installs or upgrades the agent on an OpenWrt router: as a package when dist/ has a fitting one,
# otherwise the static program alone. Settings and password on the router stay.
# The browser console is installed with it (rustylab-web, or dist/web beside the program);
# RUSTYLAB_WEB=no installs the small agent alone and removes a console that is there.
#   scripts/deploy-router.sh root@192.168.1.1 ['new-password'] [dist | package | dist/rustylab-os]
. "$(dirname "$0")/common.sh"
HOST="${1:?router, e.g. root@192.168.1.1}"
PASS="${2:-}"
FILE="${3:-dist}"
[ -e "$FILE" ] || { echo "No $FILE yet. Build it first: scripts/package-openwrt.sh" >&2; exit 1; }
exec "$ROOT/deploy/openwrt/install.sh" "$HOST" "$FILE" "$PASS"
