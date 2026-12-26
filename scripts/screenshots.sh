#!/bin/sh
# Draws the pictures used in README.md (sample data, English). CI runs this for every change on main.
#   scripts/screenshots.sh [folder]            default: shots/readme
#   APP=/path/to/rustylab-os scripts/screenshots.sh    use a program that is already built
. "$(dirname "$0")/common.sh"
OUT="${1:-shots/readme}"
APP="${APP:-}"
if [ -z "$APP" ]; then
  need_cargo
  cargo build --release --locked
  APP="$APP_BIN"
fi
PORT="${MOCK_PORT:-18080}"
RUSTYLAB_LANG=en
export RUSTYLAB_LANG
# never draw a real router that happens to be set in the environment
unset RUSTYLAB_OPENWRT_URL RUSTYLAB_OPENWRT_USER RUSTYLAB_OPENWRT_PASS RUSTYLAB_OPENWRT_WAN
mkdir -p "$OUT"

# shot <name> [options]: the made-up home; live_shot <name> [options]: a connected router
shot() { live_shot "$@" --sample; }
live_shot() {
  name="$1"; shift
  rm -f "$OUT/$name.png"
  "$APP" --screenshot "$OUT/$name.png" "$@"
  [ -s "$OUT/$name.png" ] || { echo "No picture for $name" >&2; exit 1; }
  echo "Saved $OUT/$name.png"
}

shot overview
shot overview-dark --dark
shot topology --page topology
shot clients --page clients
shot hardware --page hardware
shot connections --page proxy --tab 3
shot policy --page policy
shot containers --page docker
shot storage --page drive
shot traffic --page traffic

# the OpenWrt link, against the pretend router
"$APP" --mock-openwrt "$PORT" >/dev/null &
mock=$!
trap 'kill "$mock" 2>/dev/null || true' EXIT
trap 'exit 1' INT TERM
sleep 1
kill -0 "$mock" 2>/dev/null || { echo "The pretend router did not start (port $PORT in use?)" >&2; exit 1; }
live_shot openwrt --page overview --openwrt-url "http://127.0.0.1:$PORT" --openwrt-user root --openwrt-pass rustylab
