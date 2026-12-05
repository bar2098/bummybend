#!/usr/bin/env bash
# Build dist/bummybend-<version>-x86_64.AppImage: one file holding a relocatable Python 3.12, bummybend,
# all its Python packages and a static ffmpeg (from imageio-ffmpeg, pinned and hash-checked by the installer). Runs on any recent x86_64 Linux (SteamOS, Ubuntu, Fedora...).
#
#   packaging/linux/build-appimage.sh            (needs: uv, curl, sha256sum)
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
"$UV" pip install --python "$APY" --break-system-packages -r requirements.txt \
  "$(grep '^imageio-ffmpeg' packaging/requirements-build.txt)"

echo "== bummybend"
cp -r bummybend "$APPDIR/usr/app/"
[ -d bindings ] && cp -r bindings "$APPDIR/usr/app/"
"$APY" -m compileall -q "$APPDIR/usr/app" "$APPDIR/usr/python/lib" || true

echo "== ffmpeg (static, used only if the system has none)"
ln -s "../python/$("$APY" -c 'import imageio_ffmpeg, os, sys; print(os.path.relpath(imageio_ffmpeg.get_ffmpeg_exe(), sys.prefix))')" \
  "$APPDIR/usr/bin/ffmpeg"
"$APPDIR/usr/bin/ffmpeg" -hide_banner -version | head -1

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
# appimagetool, pinned to a release and checked against its known SHA-256 before it runs
TOOL_VERSION=1.9.1
TOOL_SHA256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
TOOL="$BUILD/appimagetool-$TOOL_VERSION"
[ -s "$TOOL" ] || curl -fL -o "$TOOL" \
  "https://github.com/AppImage/appimagetool/releases/download/$TOOL_VERSION/appimagetool-x86_64.AppImage"
echo "$TOOL_SHA256  $TOOL" | sha256sum -c -
chmod +x "$TOOL"
rm -f "$OUT/bummybend-$VERSION-$ARCH.AppImage"     # unlink first: an older copy may be running
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=$ARCH "$TOOL" --no-appstream "$APPDIR" "$OUT/bummybend-$VERSION-$ARCH.AppImage"
echo "built $OUT/bummybend-$VERSION-$ARCH.AppImage"
