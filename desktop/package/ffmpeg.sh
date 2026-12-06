#!/usr/bin/env bash
# Fetch the ffmpeg that ships inside the packaged apps: a pinned static build, checked against its SHA-256,
# and the licence text published with that build.
#
#   desktop/package/ffmpeg.sh linux-x64|darwin-arm64|darwin-x64|win32-x64 OUTFILE [LICENCE_OUTFILE]
#
# Builds from https://github.com/eugeneware/ffmpeg-static (ffmpeg 6.1.1, GPL: includes x264, which the H.264
# effects need). bummybend only ever runs ffmpeg as a separate program. Without LICENCE_OUTFILE the licence
# goes beside the binary as ffmpeg-LICENSE.txt.
set -euo pipefail
TAG=b6.1.1
GPL3=8ceb4b9ee5adedde47b31e975c1d90c73ad27b6b165a1dcd80c7c545eb65b903
case "$1" in
  linux-x64)    SUM=bfe8a8fc511530457b528c48d77b5737527b504a3797a9bc4866aeca69c2dffa; LSUM=$GPL3 ;;
  darwin-arm64) SUM=8923876afa8db5585022d7860ec7e589af192f441c56793971276d450ed3bbfa
                LSUM=cb48bf09a11f5fb576cddb0431c8f5ed0a60157a9ec942adffc13907cbe083f2 ;;
  darwin-x64)   SUM=929b375c1182d956c51f7ac25e0b2b0411fb01f6f407aa15c9758efeb4242106
                LSUM=2e1d16c72fd74e12063776371da757322f8b77589386532f4fd8634bde7de1af ;;
  win32-x64)    SUM=8883a3dffbd0a16cf4ef95206ea05283f78908dbfb118f73c83f4951dcc06d77; LSUM=$GPL3 ;;
  *) echo "unknown platform $1"; exit 1 ;;
esac
LICENCE="${3:-$(dirname "$2")/ffmpeg-LICENSE.txt}"
BASE="https://github.com/eugeneware/ffmpeg-static/releases/download/$TAG"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
fetch() {   # URL, its SHA-256, where to keep it
  curl -fL --retry 3 -o "$3" "$1"
  local got
  if command -v sha256sum >/dev/null; then got="$(sha256sum "$3" | cut -d' ' -f1)"; else got="$(shasum -a 256 "$3" | cut -d' ' -f1)"; fi
  [ "$got" = "$2" ] || { echo "$1 does not match its checksum (got $got)"; exit 1; }
}
fetch "$BASE/ffmpeg-$1.gz" "$SUM" "$TMP/ffmpeg.gz"
fetch "$BASE/$1.LICENSE" "$LSUM" "$TMP/licence"
mkdir -p "$(dirname "$2")" "$(dirname "$LICENCE")"
gunzip -c "$TMP/ffmpeg.gz" > "$2"
chmod +x "$2"
cp "$TMP/licence" "$LICENCE"
echo "ffmpeg ($1, $TAG) -> $2"
