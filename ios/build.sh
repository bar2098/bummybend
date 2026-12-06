#!/usr/bin/env bash
# Build bummybend for iOS with Rust and Xcode's command-line tools: nothing to click in Xcode.
#
#   ios/build.sh            dist/bummybend-<version>-ios-unsigned.ipa: for sideloading tools (SideStore, AltStore,
#                           Sideloadly), which sign it with the user's own Apple ID, and for CI releases
#   ios/build.sh install    sign it with this Mac's Apple Development identity (Xcode makes the provisioning
#                           profile), install it on the connected iPhone / iPad and start it
#   ios/build.sh selftest   install, then run every reference patch on the device's GPU and print the result
#   ios/build.sh lib        only the Rust library (before building from Xcode itself)
#
# Needs: Xcode with the iOS platform, and rustup target aarch64-apple-ios. To install: an Apple ID signed in
# under Xcode > Settings > Accounts, and a paired, unlocked device with Developer Mode on.
# BUMMY_TEAM (the 10-character team id), BUMMY_DEVICE (a UDID) and BUMMY_BUNDLE_ID replace what the script
# finds by itself. A free Apple ID signs for 7 days at a time: run `ios/build.sh install` again after that.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
MODE="${1:-ipa}"
VERSION="${VERSION:-$(git -C "$ROOT" describe --tags --always 2>/dev/null || echo dev)}"
CODE="${VERSION_CODE:-$(git -C "$ROOT" rev-list --count HEAD 2>/dev/null || echo 1)}"
# iOS wants numbers for the version it shows: the tag's (v1.2.3 -> 1.2.3), or the project's own between tags
SHORT="$(sed -nE 's/^v?([0-9]+\.[0-9]+(\.[0-9]+)?)$/\1/p' <<<"$VERSION")"
# ".noindex": Spotlight leaves the folder alone, so the iOS app bundles in it are not listed among the Mac's apps
OUT="$ROOT/build/ios.noindex"
APP="$OUT/derived/Build/Products/Release-iphoneos/bummybend.app"
mkdir -p "$OUT" "$ROOT/dist"

echo "== Rust library (arm64)"
(cd "$ROOT" && IPHONEOS_DEPLOYMENT_TARGET=16.0 cargo build --release -p bummybend-ios --target aarch64-apple-ios)
[ "$MODE" = lib ] && exit 0

xcode() {
  xcodebuild -project "$HERE/bummybend.xcodeproj" -scheme bummybend -configuration Release -derivedDataPath "$OUT/derived" \
    -quiet CURRENT_PROJECT_VERSION="$CODE" ${SHORT:+MARKETING_VERSION="$SHORT"} "$@" build
}

if [ "$MODE" = ipa ]; then
  echo "== app (unsigned)"
  xcode -destination generic/platform=iOS CODE_SIGNING_ALLOWED=NO
  IPA="$ROOT/dist/bummybend-$VERSION-ios-unsigned.ipa"
  rm -rf "$OUT/Payload" "$IPA" && mkdir "$OUT/Payload" && cp -R "$APP" "$OUT/Payload/"
  (cd "$OUT" && zip -q -r -y "$IPA" Payload)
  rm -rf "$OUT/Payload"
  echo "built $IPA ($(du -h "$IPA" | cut -f1))"
  exit 0
fi
[ "$MODE" = install ] || [ "$MODE" = selftest ] || { echo "usage: ios/build.sh [ipa | install | selftest | lib]"; exit 1; }

# the team is the "OU" of the signing certificate (the id in brackets after the name is not it)
TEAM="${BUMMY_TEAM:-$(security find-certificate -c "Apple Development" -p 2>/dev/null | openssl x509 -noout -subject -nameopt multiline 2>/dev/null \
  | sed -n 's/^ *organizationalUnitName *= *//p' | head -1)}"
[ -n "$TEAM" ] || { echo "no Apple Development signing identity in the keychain: sign in under Xcode > Settings > Accounts, or set BUMMY_TEAM"; exit 1; }
DEVICE="${BUMMY_DEVICE:-$(xcrun devicectl list devices 2>/dev/null | grep -v unavailable | grep -oE '[0-9A-F]{8}-[0-9A-F]{16}|[0-9A-F]{8}(-[0-9A-F]{4}){3}-[0-9A-F]{12}' | head -1)}"
[ -n "$DEVICE" ] || { echo "no iPhone or iPad found: plug it in, unlock it and trust this Mac (or set BUMMY_DEVICE)"; exit 1; }
BUNDLE="${BUMMY_BUNDLE_ID:-org.bummybend.app}"

echo "== app (signed by team $TEAM for device $DEVICE)"
xcode -destination "id=$DEVICE" -allowProvisioningUpdates -allowProvisioningDeviceRegistration DEVELOPMENT_TEAM="$TEAM" PRODUCT_BUNDLE_IDENTIFIER="$BUNDLE"
echo "== install"
xcrun devicectl device install app --device "$DEVICE" "$APP"
if [ "$MODE" = install ]; then
  xcrun devicectl device process launch --terminate-existing --device "$DEVICE" "$BUNDLE"
  exit 0
fi

echo "== self-test on the device's GPU"
# the app prints the result on its console. --console stays attached for as long as the app runs, so it is
# stopped once the line is there (which stops the app too: devicectl passes the signal on)
LOG="$OUT/selftest.log"
xcrun devicectl device process launch --console --terminate-existing --device "$DEVICE" "$BUNDLE" -- --selftest >"$LOG" 2>&1 &
CONSOLE=$!
for _ in $(seq 180); do
  if grep -q "selftest: " "$LOG" || ! kill -0 "$CONSOLE" 2>/dev/null; then break; fi
  sleep 1
done
kill "$CONSOLE" 2>/dev/null || true
grep -E "selftest: |^FAILED: " "$LOG" || { cat "$LOG"; echo "the self-test gave no result"; exit 1; }
grep -q "selftest: PASS" "$LOG"
