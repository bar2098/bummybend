#!/usr/bin/env bash
# Build dist/bummybend-<version>-macos-<arch>.zip holding bummybend.app, from a built binary.
#
#   desktop/package/macos.sh                         (after: cargo build --release -p desktop)
#   TARGET=x86_64-apple-darwin desktop/package/macos.sh   (after building with --target)
#   BUNDLE_FFMPEG=1 ...                              put the pinned static ffmpeg inside (release builds)
#
# The app is ad-hoc signed (no Apple developer account): the first launch needs right-click > Open.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
VERSION="${VERSION:-$(git -C "$ROOT" describe --tags --always 2>/dev/null || echo dev)}"
TARGET="${TARGET:-}"
BIN="${BUMMY_BIN:-$ROOT/target/${TARGET:+$TARGET/}release/bummybend}"
[ -x "$BIN" ] || { echo "no binary at $BIN (run: cargo build --release -p desktop)"; exit 1; }
case "${TARGET:-$(uname -m)}" in x86_64*) ARCH=x64; FF=darwin-x64 ;; *) ARCH=arm64; FF=darwin-arm64 ;; esac
OUT="$ROOT/dist"
APP="$OUT/bummybend.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp "$BIN" "$APP/Contents/MacOS/bummybend"
if [ "${BUNDLE_FFMPEG:-0}" = 1 ]; then
  "$HERE/ffmpeg.sh" "$FF" "$APP/Contents/MacOS/ffmpeg" "$APP/Contents/Resources/ffmpeg-LICENSE.txt"
fi

# the icon, in the sizes macOS wants
ICONS="$ROOT/build/bummybend.iconset"
rm -rf "$ICONS" && mkdir -p "$ICONS"
for s in 16 32 128 256; do
  sips -z $s $s "$ROOT/assets/icon.png" --out "$ICONS/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$ROOT/assets/icon.png" --out "$ICONS/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONS" -o "$APP/Contents/Resources/bummybend.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>bummybend</string>
  <key>CFBundleDisplayName</key><string>bummybend</string>
  <key>CFBundleIdentifier</key><string>org.bummybend.app</string>
  <key>CFBundleExecutable</key><string>bummybend</string>
  <key>CFBundleIconFile</key><string>bummybend</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION#v}</string>
  <key>CFBundleVersion</key><string>${VERSION#v}</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSCameraUsageDescription</key><string>bummybend bends the video from your capture card or camera.</string>
  <key>NSMicrophoneUsageDescription</key><string>bummybend can mix live sound into the video data.</string>
</dict>
</plist>
PLIST
codesign --force --deep --sign - "$APP"
ZIP="$OUT/bummybend-$VERSION-macos-$ARCH.zip"
rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"   # ditto keeps the app's signature intact (zip would not)
echo "built $ZIP ($(du -h "$ZIP" | cut -f1))"
