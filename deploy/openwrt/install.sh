#!/bin/sh
# Copies the router agent to an OpenWrt router and starts it.
#   ./deploy/openwrt/install.sh root@192.168.1.1 dist/rustylab-os 'choose-a-password'
set -eu
HOST="${1:?router, e.g. root@192.168.1.1}"
BIN="${2:?path to the built rustylab-os file}"
PASS="${3:?password for the web console}"
case "$PASS" in
  *"'"*|*'"'*|*'\'*) echo "Please use a password without quotes or backslashes." >&2; exit 1 ;;
esac
HERE="$(cd "$(dirname "$0")" && pwd)"

scp -O "$BIN" "$HOST:/usr/bin/rustylab-os"
scp -O "$HERE/rustylab-agent.init" "$HOST:/etc/init.d/rustylab-agent"
# lets the window app start the speed test on the router
ssh "$HOST" "mkdir -p /usr/share/rpcd/acl.d"
scp -O "$HERE/rustylab-acl.json" "$HOST:/usr/share/rpcd/acl.d/rustylab.json"
ssh "$HOST" "chmod +x /usr/bin/rustylab-os /etc/init.d/rustylab-agent && mkdir -p /etc/rustylab && umask 077 && printf \"RUSTYLAB_PASSWORD='%s'\n\" '$PASS' > /etc/rustylab/agent.env && /etc/init.d/rustylab-agent enable && /etc/init.d/rustylab-agent restart"
echo "Open http://${HOST#*@}:4180/ (user: anything, password: the one you chose)"
echo "Packet capture (Traffic page) also needs tcpdump on the router: opkg update && opkg install tcpdump"
