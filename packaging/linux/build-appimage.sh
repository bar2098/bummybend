#!/usr/bin/env bash
# Build dist/bummybend-<version>-x86_64.AppImage: one file holding a relocatable Python 3.12, bummybend,
# all its Python packages and a static ffmpeg. Runs on any recent x86_64 Linux (SteamOS, Ubuntu, Fedora...).
#
#   packaging/linux/build-appimage.sh            (needs: uv, curl, tar, xz)
#
# Uses the host's GPU driver (Vulkan) and audio; nothing is installed on the build machine outside build/.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
VERSION="${VERSION:-$(git describe --tags --always 2>/dev/null || echo dev)}"
ARCH=x86_64
BUILD="$ROOT/build/appimage"
APPDIR="$BUILD/AppDir"
OUT="$ROOT/dist"
UV="${UV:-$(command -v uv || echo "$ROOT/.tools/bin/uv")}"

rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/app" "$OUT"

echo "== Python 3.12 (relocatable build from python-build-standalone, via uv)"
"$UV" python install 3.12
PY="$("$UV" python find 3.12)"
PYHOME="$(cd "$(dirname "$(readlink -f "$PY")")/.." && pwd)"
cp -a "$PYHOME" "$APPDIR/usr/python"
find "$APPDIR/usr/python" -name EXTERNALLY-MANAGED -delete
APY="$APPDIR/usr/python/bin/python3"

echo "== Python packages"
"$UV" pip install --python "$APY" --break-system-packages -r requirements.txt

echo "== bummybend"
cp -r bummybend "$APPDIR/usr/app/"
[ -d bindings ] && cp -r bindings "$APPDIR/usr/app/"
"$APY" -m compileall -q "$APPDIR/usr/app" "$APPDIR/usr/python/lib" || true

echo "== ffmpeg (static, used only if the system has none)"
FF="$BUILD/ffmpeg.tar.xz"
[ -s "$FF" ] || curl -fL -o "$FF" \
  https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz
tar -xJf "$FF" -C "$BUILD" --wildcards '*/bin/ffmpeg' --strip-components=2 -O > "$APPDIR/usr/bin/ffmpeg"
chmod +x "$APPDIR/usr/bin/ffmpeg"

echo "== AppDir files"
cp packaging/bummybend.png "$APPDIR/bummybend.png"
cat > "$APPDIR/bummybend.desktop" <<DESK
[Desktop Entry]
Type=Application
Name=bummybend
Comment=Live databending of a capture card or video
Exec=bummybend
Icon=bummybend
Terminal=false
Categories=AudioVideo;Video;
DESK
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
# The system's ffmpeg comes first (it may have hardware decoding); the bundled one is the fallback.
export PATH="$PATH:$HERE/usr/bin"
export PYTHONPATH="$HERE/usr/app" PYTHONNOUSERSITE=1 PYTHONDONTWRITEBYTECODE=1
exec "$HERE/usr/python/bin/python3" -m bummybend "$@"
RUN
chmod +x "$APPDIR/AppRun"

echo "== AppImage"
TOOL="$BUILD/appimagetool"
[ -x "$TOOL" ] || { curl -fL -o "$TOOL" \
  https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage; chmod +x "$TOOL"; }
rm -f "$OUT/bummybend-$VERSION-$ARCH.AppImage"     # unlink first: an older copy may be running
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=$ARCH "$TOOL" --no-appstream "$APPDIR" "$OUT/bummybend-$VERSION-$ARCH.AppImage"
echo "built $OUT/bummybend-$VERSION-$ARCH.AppImage"
