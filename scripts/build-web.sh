#!/bin/sh
# Builds the window app for the browser (WebAssembly) -> dist/web
#   scripts/build-web.sh [folder]
# The router agent hands it out when these files are in /usr/share/rustylab/web/ on the router.
# Needs wasm-bindgen in the version of Cargo.lock; when it is missing this says how to get it.
. "$(dirname "$0")/common.sh"
need_cargo
OUT="${1:-dist/web}"
TARGET=wasm32-unknown-unknown
WANT="$(sed -n '/^name = "wasm-bindgen"$/{n;s/version = "\(.*\)"/\1/p;}' Cargo.lock)"

BINDGEN=
for tool in "$ROOT/target/wasm-tools/bin/wasm-bindgen" "$(command -v wasm-bindgen || true)"; do
  if [ -x "$tool" ] && [ "$("$tool" --version)" = "wasm-bindgen $WANT" ]; then BINDGEN="$tool"; break; fi
done
[ -n "$BINDGEN" ] || {
  echo "Missing tool: wasm-bindgen $WANT. Install it with:" >&2
  echo "  cargo install wasm-bindgen-cli --version $WANT --locked --root target/wasm-tools" >&2
  exit 1
}

cargo build --locked --profile web --target "$TARGET"

WORK="$(mktemp -d "$RUN_DIR/web.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
"$BINDGEN" --target web --no-typescript --remove-name-section --remove-producers-section \
  --out-dir "$WORK" --out-name app "target/$TARGET/web/rustylab-os.wasm"
[ ! -d "$WORK/snippets" ] || { echo "The build made extra script files the agent does not serve." >&2; exit 1; }
# smaller still, where binaryen is installed
if command -v wasm-opt >/dev/null 2>&1; then
  wasm-opt -Os "$WORK/app_bg.wasm" -o "$WORK/small.wasm"
  mv "$WORK/small.wasm" "$WORK/app_bg.wasm"
fi

# the version is made from the content: the same files keep the same address
cp src/webapp/boot.js "$WORK/boot.js"
VERSION="$(cat "$WORK/app_bg.wasm" "$WORK/app.js" "$WORK/boot.js" | git hash-object --stdin | cut -c1-16)"
raw="$(wc -c < "$WORK/app_bg.wasm" | tr -d ' ')"

mkdir -p "$OUT"
sed "s/VERSION/$VERSION/" src/webapp/index.html > "$OUT/index.html"
cp "$WORK/boot.js" "$OUT/boot.js"
gzip -9 -n -c "$WORK/app.js" > "$OUT/app.js.gz"
gzip -9 -n -c "$WORK/app_bg.wasm" > "$OUT/app.wasm.gz"
echo "Browser console: $OUT (version $VERSION)"
echo "  app.wasm $raw bytes, compressed $(wc -c < "$OUT/app.wasm.gz" | tr -d ' ') bytes"
