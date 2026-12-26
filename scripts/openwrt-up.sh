#!/bin/sh
# Everything in one go: boots OpenWrt with the router agent in Docker, waits for it, opens the
# window app already connected to it, and removes the container again when you close the window.
#   scripts/openwrt-up.sh                the whole thing
#   scripts/openwrt-up.sh --keep         leave the router running after the window is closed
# Other options go to the window app, e.g.  scripts/openwrt-up.sh --page traffic --dark
# A router that was already running is left running.
. "$(dirname "$0")/common.sh"
need docker "Install Docker Desktop and start it."
need curl "Install curl."
need_cargo

KEEP=0
if [ "${1:-}" = "--keep" ]; then KEEP=1; shift; fi

compose() { docker compose --profile router "$@"; }
[ -n "$(compose ps -q --status running openwrt-agent)" ] && KEEP=1
cleanup() {
  if [ "$KEEP" -eq 0 ]; then
    echo "Removing the OpenWrt container..."
    compose rm -sf openwrt-agent >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM

"$ROOT/scripts/docker.sh" openwrt

URL=http://127.0.0.1:8081
LOGIN='{"jsonrpc":"2.0","id":1,"method":"call","params":["00000000000000000000000000000000","session","login",{"username":"root","password":"rustylab"}]}'
printf 'Waiting for the router to boot'
i=0
until curl -s -m 2 "$URL/ubus" -d "$LOGIN" 2>/dev/null | grep -q ubus_rpc_session &&
      [ "$(curl -s -m 2 -o /dev/null -w '%{http_code}' http://127.0.0.1:4180/)" != 000 ]; do
  i=$((i + 1))
  if [ "$i" -ge 60 ]; then
    echo
    echo "The router did not answer within a minute. Its log:" >&2
    compose logs --tail 30 openwrt-agent >&2
    exit 1
  fi
  printf '.'
  sleep 1
done
echo " ready."

# the app connects by itself when the address comes from the environment
RUSTYLAB_OPENWRT_URL=$URL RUSTYLAB_OPENWRT_USER=root RUSTYLAB_OPENWRT_PASS=rustylab RUSTYLAB_OPENWRT_WAN=eth0 \
  cargo run --release -- "$@"
