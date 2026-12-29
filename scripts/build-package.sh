#!/bin/sh
# Builds the packages for every supported router (x86-64 and 64-bit ARM) and the browser console -> dist/
#   scripts/build-package.sh
# Nothing to set: the release number is counted up by itself, missing wasm tools are installed and
# Docker Desktop is started on a Mac. Then install on any of these routers with
#   scripts/deploy-router.sh root@192.168.1.1
# which picks the package for that router. PACKAGE_RELEASE and OUT can still be given.
. "$(dirname "$0")/common.sh"
need_cargo
need docker "Install Docker Desktop and start it."
if ! docker info >/dev/null 2>&1; then
  [ "$(uname)" = Darwin ] || { echo "Docker is not running. Start it and try again." >&2; exit 1; }
  echo "Starting Docker Desktop..."
  open -a Docker || { echo "Docker is not running. Start it and try again." >&2; exit 1; }
  i=0
  until docker info >/dev/null 2>&1; do
    i=$((i + 1))
    [ "$i" -le 60 ] || { echo "Docker did not start within 2 minutes." >&2; exit 1; }
    sleep 2
  done
fi

# two builds in one folder overwrite each other's files and fail in odd ways
LOCK="$RUN_DIR/build-package.lock"
if ! mkdir "$LOCK" 2>/dev/null; then
  other="$(cat "$LOCK/pid" 2>/dev/null || true)"
  if [ -n "$other" ] && kill -0 "$other" 2>/dev/null; then
    echo "A package build is already running here (pid $other). Wait for it to finish." >&2
    exit 1
  fi
  # left by a build that was killed
fi
echo $$ > "$LOCK/pid"
trap 'rm -rf "$LOCK"' EXIT
trap 'exit 1' INT TERM

# what scripts/build-web.sh needs
if command -v rustup >/dev/null 2>&1; then
  rustup target list --installed | grep -qx wasm32-unknown-unknown || rustup target add wasm32-unknown-unknown
fi
want="$(sed -n '/^name = "wasm-bindgen"$/{n;s/version = "\(.*\)"/\1/p;}' Cargo.lock)"
have=no
for tool in "$ROOT/target/wasm-tools/bin/wasm-bindgen" "$(command -v wasm-bindgen || true)"; do
  if [ -x "$tool" ] && [ "$("$tool" --version)" = "wasm-bindgen $want" ]; then have=yes; fi
done
[ "$have" = yes ] || cargo install wasm-bindgen-cli --version "$want" --locked --root target/wasm-tools

# Higher than every build before, so that a router always takes it as an upgrade: the number of
# commits, or one more than what is already in the output folder.
OUT="${OUT:-dist}"
if [ -z "${PACKAGE_RELEASE:-}" ]; then
  PACKAGE_RELEASE="$(git rev-list --count HEAD 2>/dev/null || echo 1)"
  for f in "$OUT"/rustylab-agent_*; do
    old="$(printf '%s\n' "${f##*/}" | sed -n 's/^rustylab-agent_[^_]*-r\([0-9][0-9]*\)_.*/\1/p')"
    if [ -n "$old" ] && [ "$old" -ge "$PACKAGE_RELEASE" ]; then PACKAGE_RELEASE=$((old + 1)); fi
  done
fi
export PACKAGE_RELEASE OUT
# one list of architectures would be wrong for the other family
unset ARCHS
echo "Building release $PACKAGE_RELEASE for all routers"
scripts/package-openwrt.sh all
echo
echo "Done. Install with: scripts/deploy-router.sh root@192.168.1.1"
