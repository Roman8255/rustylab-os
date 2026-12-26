#!/bin/sh
# End-to-end check of the agent's packet capture with a real tcpdump. Runs inside the
# container of docker/capture-e2e.Dockerfile (see scripts/e2e-capture.sh); the addresses
# it sends to are documentation addresses, nothing answers them.
#   AGENT_BIN, PORT, IFACE may be set to run it elsewhere.
set -eu

AGENT_BIN="${AGENT_BIN:-rustylab-os}"
PORT="${PORT:-4180}"
IFACE="${IFACE:-eth0}"
PW=e2e-only-password
URL="http://127.0.0.1:$PORT"
AGENT_PID=

cleanup() { [ -z "$AGENT_PID" ] || kill "$AGENT_PID" 2>/dev/null || true; }
trap cleanup EXIT INT TERM

fail() { echo "FAIL: $1" >&2; exit 1; }
ok() { echo "ok: $1"; }

get() { curl -fsS -u "admin:$PW" "$URL$1"; }
# post <json> : prints the HTTP status
post() { curl -s -o /dev/null -w '%{http_code}' -u "admin:$PW" -H 'Content-Type: application/json' -d "$1" "$URL/api/traffic"; }
# seen <port> : true when a kept packet uses the port
seen() { get "/api/traffic/packets?filter=port+$1&limit=1" | grep -q '"packets":\[{'; }

send_traffic() {
  nslookup -timeout=1 e2e.example.org 192.0.2.53 >/dev/null 2>&1 || true
  curl -s -m 1 http://192.0.2.80:8080/ >/dev/null 2>&1 || true
}

# wait_for <what> <command...> : up to about 15 rounds, sending traffic in each
wait_for() {
  what="$1"
  shift
  i=0
  while [ "$i" -lt 15 ]; do
    send_traffic
    "$@" && return 0
    sleep 1
    i=$((i + 1))
  done
  get /api/traffic/status >&2 || true
  fail "$what"
}

both_seen() { seen 53 && seen 8080; }

"$AGENT_BIN" --serve --listen "127.0.0.1:$PORT" --password "$PW" --lan "$IFACE" &
AGENT_PID=$!
i=0
until get /api/traffic/status >/dev/null 2>&1; do
  [ "$i" -lt 50 ] || fail "the agent did not start"
  sleep 0.2
  i=$((i + 1))
done

[ "$(curl -s -o /dev/null -w '%{http_code}' "$URL/api/traffic/packets")" = 401 ] || fail "packets without a password"
[ "$(curl -s -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json' -d '{"action":"start"}' "$URL/api/traffic")" = 401 ] || fail "start without a password"
ok "the password is required"

[ "$(post '{"action":"start","preset":"port","value":"80 or port 22"}')" = 400 ] || fail "a free-form preset was not refused"
get /api/traffic/status | grep -q '"running":false' || fail "a refused preset started a capture"
ok "a free-form preset is refused"

[ "$(post '{"action":"start"}')" = 200 ] || fail "start"
wait_for "did not capture DNS and web traffic" both_seen
[ -n "$(pgrep -P "$AGENT_PID")" ] || fail "no capture process"
ok "everything is captured"
[ "$(get /api/traffic/pcap | head -c 4 | od -An -tx1 | tr -d ' \n')" = d4c3b2a1 ] || fail "the download is not a pcap file"
get /api/traffic/flows | grep -q '192.0.2.53' || fail "no flow to the name server"
ok "pcap download and connections"

[ "$(post '{"action":"stop"}')" = 200 ] || fail "stop"
[ -z "$(pgrep -P "$AGENT_PID")" ] || fail "tcpdump is still running after stop"
ok "stop leaves no process behind"
get /api/traffic/status | grep -q '"kernel_dropped":[0-9]' || fail "tcpdump did not say what the kernel dropped"
ok "the kernel's count of dropped packets is known after stop"

[ "$(post '{"action":"clear"}')" = 200 ] || fail "clear"
[ "$(post '{"action":"start","preset":"dns"}')" = 200 ] || fail "start with the DNS preset"
wait_for "did not capture DNS with the DNS preset" seen 53
sleep 1
! seen 8080 || fail "the DNS preset let web traffic through"
ok "the DNS preset captures DNS only"
[ "$(post '{"action":"stop"}')" = 200 ] || fail "stop"

echo "Capture end-to-end test passed."
