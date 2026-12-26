#!/bin/sh
# Tests the OpenWrt packages and the installer in real OpenWrt systems (Docker): install, password,
# upgrade, backup, removal. Needs a built static agent for this computer's processor.
#   scripts/e2e-package.sh [static program] [OpenWrt version...]
# Publishes no ports; the containers get no rights beyond their own network.
. "$(dirname "$0")/common.sh"
need docker "Install Docker Desktop and start it."
case "$(uname -m)" in
  arm64|aarch64) FAMILY=aarch64 ARCH=aarch64_generic BOARD=armsr-armv8 PLATFORM=linux/aarch64_generic ;;
  *) FAMILY=x86_64 ARCH=x86_64 BOARD=x86-64 PLATFORM=linux/amd64 ;;
esac
BIN="${1:-}"
[ "$#" -eq 0 ] || shift
[ "$#" -gt 0 ] || set -- 23.05.6 24.10.8 25.12.7
if [ -z "$BIN" ]; then
  BIN="$RUN_DIR/agent-$FAMILY/rustylab-os"
  scripts/package-router.sh "$FAMILY-unknown-linux-musl" "$(dirname "$BIN")"
fi

DIR="$RUN_DIR/e2e-package"
rm -rf "$DIR" && mkdir -p "$DIR/pkg" "$DIR/shim"
cp "$BIN" "$DIR/pkg/old-program"
# the second version has another program: one more byte at the end, which it does not mind
{ cat "$BIN"; echo; } > "$DIR/newer"
ARCHS="$ARCH" OUT="$DIR/pkg" scripts/package-openwrt.sh "$FAMILY" "$BIN"
ARCHS="$ARCH" OUT="$DIR/pkg" PACKAGE_RELEASE=2 scripts/package-openwrt.sh "$FAMILY" "$DIR/newer"
cp docker/package-test-old.init "$DIR/pkg/old.init"

# "ssh" for install.sh: runs the command in the container named as host instead
cat > "$DIR/shim/ssh" <<'EOF'
#!/bin/sh
while [ "$#" -gt 0 ]; do
  case "$1" in -O) exit 0 ;; -o) shift 2 ;; *) break ;; esac
done
exec docker exec -i "${1#*@}" sh -c "$2"
EOF
chmod +x "$DIR/shim/ssh"

NAMES=
cleanup() {
  # shellcheck disable=SC2086 # a list of names
  [ -z "$NAMES" ] || docker rm -f $NAMES >/dev/null 2>&1 || true
}
trap cleanup EXIT
trap 'exit 1' INT TERM

in_box() { docker exec "$1" sh -c "$2"; }

# installer <container> : the box runs the agent of the first installer now
installer() {
  box="$1"
  install() { PATH="$DIR/shim:$PATH" deploy/openwrt/install.sh "root@$box" "$@"; }
  value() { in_box "$box" 'echo "$(uci get rustylab.agent.port) $(cat /etc/rustylab/password) $(ls -l /etc/rustylab/password | cut -c1-10)"'; }
  # the program alone, over the running one
  install "$DIR/newer" || return 1
  [ "$(value)" = '4190 e2e "only" $pass -rw-------' ] || { echo "FAIL: install.sh lost settings: $(value)"; return 1; }
  in_box "$box" 'sleep 1; [ "$(readlink /proc/$(pgrep -f "^/usr/bin/rustylab-os --serve")/exe)" = /usr/bin/rustylab-os ] && [ ! -e /etc/rustylab/agent.env ]' ||
    { echo "FAIL: install.sh did not start the new program"; return 1; }
  # the fitting package from a folder, with a new password that has quotes
  # (the newer of the two versions there)
  install "$DIR/pkg" "it's \"new\" \\ 1" > "$DIR/$version.install" || { cat "$DIR/$version.install"; return 1; }
  grep -q -- "-r2" "$DIR/$version.install" || { echo "FAIL: install.sh did not take the newer package"; return 1; }
  [ "$(value)" = "4190 it's \"new\" \\ 1 -rw-------" ] || { echo "FAIL: install.sh with a package: $(value)"; return 1; }
  in_box "$box" 'ls /lib/apk/packages/rustylab-agent.list /usr/lib/opkg/info/rustylab-agent.list 2>/dev/null | grep -q .' || { echo "FAIL: not installed as a package"; return 1; }
  ! install "$DIR/newer" 2>/dev/null || { echo "FAIL: install.sh wrote over a package"; return 1; }
  echo "ok: install.sh keeps settings, with the program alone and with the package"
}

run() {
  version="$1"
  box="$2"
  image="openwrt/rootfs:$BOARD-$version"
  docker image inspect "$image" >/dev/null 2>&1 || docker pull -q --platform "$PLATFORM" "$image" >/dev/null 2>&1 || docker pull -q "$image" >/dev/null || return 1
  docker run -d --name "$box" --cap-add NET_ADMIN -v "$DIR/pkg:/pkg:ro" -v "$ROOT/docker/package-test.sh:/package-test.sh:ro" "$image" /sbin/init 2>/dev/null >/dev/null || return 1
  i=0
  until in_box "$box" 'ubus call network.interface.lan status | grep -q "\"up\": true" && ubus list uci && [ -e /etc/rc.d/S95done ] && [ -z "$(ls /etc/uci-defaults)" ] && pgrep uhttpd' >/dev/null 2>&1; do
    [ "$i" -lt 60 ] || { echo "FAIL: OpenWrt did not start"; return 1; }
    sleep 1
    i=$((i + 1))
  done
  docker exec "$box" sh /package-test.sh "$ARCH" && installer "$box"
}

failed=
PIDS=
for version in "$@"; do
  box="rustylab-e2e-$$-$version"
  NAMES="$NAMES $box"
  { if run "$version" "$box"; then echo passed; else echo failed; fi > "$DIR/$version.log" 2>&1; } &
  PIDS="$PIDS $!"
done
# shellcheck disable=SC2086 # a list of numbers
wait $PIDS
for version in "$@"; do
  echo "== OpenWrt $version"
  cat "$DIR/$version.log"
  [ "$(tail -n 1 "$DIR/$version.log")" = passed ] || failed="$failed $version"
done
[ -z "$failed" ] || { echo "Package test failed on:$failed" >&2; exit 1; }
echo "Package test passed on: $*"
