#!/bin/sh
# Packs the router agent as OpenWrt packages -> dist/rustylab-agent_<version>_<architecture>.{ipk,apk}
#   scripts/package-openwrt.sh                       x86-64 routers
#   scripts/package-openwrt.sh aarch64               64-bit ARM routers
#   scripts/package-openwrt.sh all                   both
#   scripts/package-openwrt.sh x86_64 path/to/bin    with a static agent that is already built
# With them rustylab-web_<version>_{all.ipk,noarch.apk}: the browser console, for every router.
# It is built here (scripts/build-web.sh, into <OUT>/web); WEB=folder takes one that is already built,
# WEB=no makes the agent's packages only.
# .ipk is for OpenWrt 23.05 and 24.10 (opkg), .apk for 25.12 and newer. The packages are not signed.
# Environment: PACKAGE_RELEASE (default 1), OUT (default dist), ARCHS (only these architecture names).
. "$(dirname "$0")/common.sh"
need docker "Install Docker Desktop and start it."
FAMILY="${1:-x86_64}"
BIN="${2:-}"
OUT="${OUT:-dist}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)-r${PACKAGE_RELEASE:-1}"
LIMIT=$((2 * 1024 * 1024)) # bytes per package; small routers have 16 MB of flash or less
WEB_LIMIT=$((3 * 1024 * 1024)) # the browser console is optional and may be bigger
WEB="${WEB:-}"
# first, so that a missing tool shows before the long builds
if [ -z "$WEB" ]; then
  WEB="$OUT/web"
  scripts/build-web.sh "$WEB" || { echo "No browser console. For the agent's packages alone: WEB=no" >&2; exit 1; }
elif [ "$WEB" != no ]; then
  for f in index.html boot.js app.js.gz app.wasm.gz; do
    [ -f "$WEB/$f" ] || { echo "$WEB/$f is missing. Build the console: scripts/build-web.sh $WEB" >&2; exit 1; }
  done
fi

pack() {
  family="$1"
  bin="$2"
  case "$family" in
    x86_64) archs="x86_64" ;;
    aarch64) archs="aarch64_generic aarch64_cortex-a53 aarch64_cortex-a72 aarch64_cortex-a76" ;;
    *) echo "Unknown kind of router: $family (x86_64, aarch64 or all)" >&2; exit 1 ;;
  esac
  archs="${ARCHS:-$archs}"
  if [ -z "$bin" ]; then
    bin="$RUN_DIR/agent-$family/rustylab-os"
    scripts/package-router.sh "$family-unknown-linux-musl" "$(dirname "$bin")"
  fi
  in="$RUN_DIR/package-in-$$"
  rm -rf "$in" && mkdir -p "$in/web" "$OUT"
  cp "$bin" "$in/rustylab-os"
  [ "$WEB" = no ] || for f in index.html boot.js app.js.gz app.wasm.gz; do cp "$WEB/$f" "$in/web/$f"; done
  # an older console of the same version must not stay beside the new agent
  rm -f "$OUT/rustylab-web_${VERSION}_all.ipk" "$OUT/rustylab-web_${VERSION}_noarch.apk"
  docker build --progress=plain -f docker/package.Dockerfile --build-context "bin=$in" --build-context "web=$in/web" --build-arg "ARCHS=$archs" \
    --build-arg "VERSION=$VERSION" --build-arg "SOURCE_DATE_EPOCH=$(git log -1 --format=%ct 2>/dev/null || echo 0)" \
    -o "$OUT" . > "$RUN_DIR/package.log" 2>&1 || { cat "$RUN_DIR/package.log" >&2; exit 1; }
  rm -rf "$in"
  for arch in $archs; do
    for f in "$OUT/rustylab-agent_${VERSION}_$arch.ipk" "$OUT/rustylab-agent_${VERSION}_$arch.apk"; do
      report "$f" "$LIMIT"
    done
  done
}

report() { # report <package> <limit>
  size="$(wc -c < "$1" | tr -d ' ')"
  [ "$size" -le "$2" ] || { echo "$1 is too big: $size bytes, the limit is $2" >&2; exit 1; }
  echo "$1 ($((size / 1024)) kB)"
}

if [ "$FAMILY" = all ]; then
  pack x86_64 ""
  pack aarch64 ""
else
  pack "$FAMILY" "$BIN"
fi
[ "$WEB" = no ] || for f in "$OUT/rustylab-web_${VERSION}_all.ipk" "$OUT/rustylab-web_${VERSION}_noarch.apk"; do
  report "$f" "$WEB_LIMIT"
done
