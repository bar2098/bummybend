#!/usr/bin/env bash
# Build dist/bummybend-<version>-x86_64.AppImage from a built binary: one file that runs on any recent
# x86_64 Linux (SteamOS, Ubuntu, Fedora...). It uses the host's GPU driver (Vulkan) and sound.
#
#   desktop/package/appimage.sh                    (after: cargo build --release -p desktop)
#   BUMMY_BIN=path/to/bummybend desktop/package/appimage.sh
#   BUNDLE_FFMPEG=1 ...                            also put the pinned static ffmpeg inside (release builds);
#                                                  without it the AppImage uses the system's ffmpeg
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
VERSION="${VERSION:-$(git -C "$ROOT" describe --tags --always 2>/dev/null || echo dev)}"
BIN="${BUMMY_BIN:-$ROOT/target/release/bummybend}"
[ -x "$BIN" ] || { echo "no binary at $BIN (run: cargo build --release -p desktop)"; exit 1; }
BUILD="$ROOT/build/appimage"
APPDIR="$BUILD/AppDir"
OUT="$ROOT/dist"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$OUT"

cp "$BIN" "$APPDIR/usr/bin/bummybend"
if [ "${BUNDLE_FFMPEG:-0}" = 1 ]; then
  "$HERE/ffmpeg.sh" linux-x64 "$APPDIR/usr/bin/ffmpeg" "$APPDIR/usr/share/doc/ffmpeg/LICENSE"
fi
cp "$ROOT/assets/icon.png" "$APPDIR/bummybend.png"
cat > "$APPDIR/bummybend.desktop" <<DESK
[Desktop Entry]
Type=Application
Name=bummybend
Comment=Live video databending
Exec=bummybend
Icon=bummybend
Terminal=false
Categories=AudioVideo;Video;
DESK
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/bummybend" "$@"
RUN
chmod +x "$APPDIR/AppRun"

# appimagetool, pinned to a release and checked against its known SHA-256 before it runs
TOOL_VERSION=1.9.1
TOOL_SHA256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
TOOL="$BUILD/appimagetool-$TOOL_VERSION"
[ -s "$TOOL" ] || curl -fL --retry 3 -o "$TOOL" \
  "https://github.com/AppImage/appimagetool/releases/download/$TOOL_VERSION/appimagetool-x86_64.AppImage"
echo "$TOOL_SHA256  $TOOL" | sha256sum -c -
chmod +x "$TOOL"
APP="$OUT/bummybend-$VERSION-x86_64.AppImage"
rm -f "$APP"     # unlink first: an older copy may be running
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 "$TOOL" --no-appstream "$APPDIR" "$APP" >/dev/null
echo "built $APP ($(du -h "$APP" | cut -f1))"
