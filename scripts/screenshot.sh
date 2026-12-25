#!/bin/sh
# Saves a picture of the window app: draws about 120 frames, writes a PNG and exits.
#   scripts/screenshot.sh [file.png] [extra options, e.g. --expand-menu or --open-search heslo]
. "$(dirname "$0")/common.sh"
need_cargo
OUT="${1:-shots/now.png}"
[ $# -gt 0 ] && shift
mkdir -p "$(dirname "$OUT")"
cargo run --release -- --screenshot "$OUT" "$@"
echo "Saved $OUT"
