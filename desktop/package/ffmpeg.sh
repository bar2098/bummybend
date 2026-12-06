#!/usr/bin/env bash
# Fetch the ffmpeg that ships inside the packaged apps: a pinned static build, checked against its SHA-256.
#
#   desktop/package/ffmpeg.sh linux-x64|darwin-arm64|darwin-x64|win32-x64 OUTFILE
#
# Builds from https://github.com/eugeneware/ffmpeg-static (ffmpeg 6.1.1, GPL: includes x264, which the H.264
# effects need). bummybend only ever runs ffmpeg as a separate program.
set -euo pipefail
TAG=b6.1.1
case "$1" in
  linux-x64)    SUM=bfe8a8fc511530457b528c48d77b5737527b504a3797a9bc4866aeca69c2dffa ;;
  darwin-arm64) SUM=8923876afa8db5585022d7860ec7e589af192f441c56793971276d450ed3bbfa ;;
  darwin-x64)   SUM=929b375c1182d956c51f7ac25e0b2b0411fb01f6f407aa15c9758efeb4242106 ;;
  win32-x64)    SUM=8883a3dffbd0a16cf4ef95206ea05283f78908dbfb118f73c83f4951dcc06d77 ;;
  *) echo "unknown platform $1"; exit 1 ;;
esac
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
curl -fL --retry 3 -o "$TMP/ffmpeg.gz" "https://github.com/eugeneware/ffmpeg-static/releases/download/$TAG/ffmpeg-$1.gz"
if command -v sha256sum >/dev/null; then GOT="$(sha256sum "$TMP/ffmpeg.gz" | cut -d' ' -f1)"; else GOT="$(shasum -a 256 "$TMP/ffmpeg.gz" | cut -d' ' -f1)"; fi
[ "$GOT" = "$SUM" ] || { echo "ffmpeg download does not match its checksum (got $GOT)"; exit 1; }
gunzip -c "$TMP/ffmpeg.gz" > "$2"
chmod +x "$2"
echo "ffmpeg ($1, $TAG) -> $2"
