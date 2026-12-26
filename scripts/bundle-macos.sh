#!/bin/sh
# Builds the window app as "dist/RustyLab OS.app".
#   SIGN_IDENTITY='Apple Development: you@example.com (XXXXXXXXXX)' scripts/bundle-macos.sh
# Sign every build with the same identity (`security find-identity -v -p codesigning` lists yours):
# the Keychain then gives the saved router password to the new build without asking. Without one the
# app is signed ad hoc and macOS asks again after each build.
. "$(dirname "$0")/common.sh"
[ "$(uname -s)" = Darwin ] || { echo "This script is for macOS." >&2; exit 1; }
need_cargo

cargo build --locked --release
NEW="$ROOT/dist/.new.app"
APP="$ROOT/dist/RustyLab OS.app"
rm -rf "$NEW"
mkdir -p "$NEW/Contents/MacOS" "$NEW/Contents/Resources" "$NEW/icons.iconset"
cp "$APP_BIN" "$NEW/Contents/MacOS/"
for s in 16 32 128 256 512; do
  sips -z $s $s src/icon-macos.png --out "$NEW/icons.iconset/icon_${s}x$s.png" >/dev/null
  [ $s -eq 512 ] || sips -z $((s * 2)) $((s * 2)) src/icon-macos.png --out "$NEW/icons.iconset/icon_${s}x$s@2x.png" >/dev/null
done
iconutil -c icns "$NEW/icons.iconset" -o "$NEW/Contents/Resources/icon.icns"
rm -rf "$NEW/icons.iconset"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cat > "$NEW/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>RustyLab OS</string>
  <key>CFBundleIdentifier</key><string>local.rustylab-os</string>
  <key>CFBundleExecutable</key><string>rustylab-os</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>RustyLab OS connects to your router on the local network.</string>
</dict></plist>
PLIST
codesign --force --sign "${SIGN_IDENTITY:--}" "$NEW"
# swapped as a whole: a running app keeps its old files
rm -rf "$APP"
mv "$NEW" "$APP"
echo "$APP"
