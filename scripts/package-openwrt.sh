#!/bin/sh
# Packs the router agent as OpenWrt packages -> dist/rustylab-agent_<version>_<architecture>.{ipk,apk}
#   scripts/package-openwrt.sh                       x86-64 routers
#   scripts/package-openwrt.sh aarch64               64-bit ARM routers
#   scripts/package-openwrt.sh all                   both
#   scripts/package-openwrt.sh x86_64 path/to/bin    with a static agent that is already built
# .ipk is for OpenWrt 23.05 and 24.10 (opkg), .apk for 25.12 and newer. The packages are not signed.
# Environment: PACKAGE_RELEASE (default 1), OUT (default dist), ARCHS (only these architecture names).
. "$(dirname "$0")/common.sh"
need docker "Install Docker Desktop and start it."
FAMILY="${1:-x86_64}"
BIN="${2:-}"
OUT="${OUT:-dist}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)-r${PACKAGE_RELEASE:-1}"
LIMIT=$((2 * 1024 * 1024)) # bytes per package; small routers have 16 MB of flash or less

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
  rm -rf "$in" && mkdir -p "$in" "$OUT"
  cp "$bin" "$in/rustylab-os"
  docker build --progress=plain -f docker/package.Dockerfile --build-context "bin=$in" --build-arg "ARCHS=$archs" \
    --build-arg "VERSION=$VERSION" --build-arg "SOURCE_DATE_EPOCH=$(git log -1 --format=%ct 2>/dev/null || echo 0)" \
    -o "$OUT" . > "$RUN_DIR/package.log" 2>&1 || { cat "$RUN_DIR/package.log" >&2; exit 1; }
  rm -rf "$in"
  for arch in $archs; do
    for f in "$OUT/rustylab-agent_${VERSION}_$arch.ipk" "$OUT/rustylab-agent_${VERSION}_$arch.apk"; do
      size="$(wc -c < "$f" | tr -d ' ')"
      [ "$size" -le "$LIMIT" ] || { echo "$f is too big: $size bytes, the limit is $LIMIT" >&2; exit 1; }
      echo "$f ($((size / 1024)) kB)"
    done
  done
}

if [ "$FAMILY" = all ]; then
  pack x86_64 ""
  pack aarch64 ""
else
  pack "$FAMILY" "$BIN"
fi
