#!/usr/bin/env bash
# Build dist/bummybend-<version>-android-arm64.apk with nothing but the Android SDK + NDK, a JDK and Rust:
# no Gradle, no Android Studio. Works the same on a laptop and in CI.
#
#   android/build.sh                 (needs: ANDROID_HOME or ~/Library/Android/sdk, an NDK, rustup target
#                                     aarch64-linux-android, javac)
#
# BUMMY_DEBUG=1 makes a debuggable build for automated testing over adb (never for release).
# Signing: set BUMMY_KEYSTORE / BUMMY_KEYSTORE_PASS / BUMMY_KEY_ALIAS for a release key; without them the APK is
# signed with a throwaway debug key (fine for installing by hand, not for an app store).
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
VERSION="${VERSION:-$(git -C "$ROOT" describe --tags --always 2>/dev/null || echo dev)}"
CODE="${VERSION_CODE:-$(git -C "$ROOT" rev-list --count HEAD 2>/dev/null || echo 1)}"
SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
NDK="${ANDROID_NDK_HOME:-$(ls -d "$SDK"/ndk/* 2>/dev/null | sort | tail -1)}"
[ -d "$NDK" ] || { echo "no Android NDK found (set ANDROID_NDK_HOME)"; exit 1; }
BT="$(ls -d "$SDK"/build-tools/* | sort -V | tail -1)"
JAR="$(ls -d "$SDK"/platforms/android-* | sort -V | tail -1)/android.jar"
TC="$(ls -d "$NDK"/toolchains/llvm/prebuilt/*/bin | head -1)"
OUT="$ROOT/build/android"
rm -rf "$OUT" && mkdir -p "$OUT/classes" "$OUT/apk/lib/arm64-v8a" "$ROOT/dist"

echo "== native library (arm64)"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$TC/aarch64-linux-android26-clang"
export CC_aarch64_linux_android="$TC/aarch64-linux-android26-clang" AR_aarch64_linux_android="$TC/llvm-ar"
# C++ (OpenH264, for the H.264 effects): its runtime is linked in, so the APK carries no extra library
export CXX_aarch64_linux_android="$TC/aarch64-linux-android26-clang++" CXXSTDLIB_aarch64_linux_android=c++_static
# 16 KB pages: required by Android 15+ devices
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
(cd "$ROOT" && cargo build --release -p bummybend-android --target aarch64-linux-android)
cp "$ROOT/target/aarch64-linux-android/release/libbummybend.so" "$OUT/apk/lib/arm64-v8a/"

echo "== Java"
# (find | xargs: the paths may contain spaces)
find "$HERE/java" -name '*.java' -print0 | xargs -0 javac -nowarn -source 11 -target 11 -Xlint:-options -classpath "$JAR" -d "$OUT/classes"
find "$OUT/classes" -name '*.class' -print0 | xargs -0 "$BT/d8" --release --lib "$JAR" --min-api 26 --output "$OUT/apk"

echo "== package"
"$BT/aapt2" compile --dir "$HERE/res" -o "$OUT/res.zip"
# BUMMY_DEBUG=1: a debuggable build, which also accepts the test launch options (see MainActivity.applyExtras)
"$BT/aapt2" link -I "$JAR" --manifest "$HERE/AndroidManifest.xml" --version-code "$CODE" --version-name "$VERSION" \
  --min-sdk-version 26 --target-sdk-version 35 ${BUMMY_DEBUG:+--debug-mode} -o "$OUT/unsigned.apk" "$OUT/res.zip"
(cd "$OUT/apk" && zip -q -r ../unsigned.apk classes.dex && zip -q -0 -r ../unsigned.apk lib)
"$BT/zipalign" -f -P 16 4 "$OUT/unsigned.apk" "$OUT/aligned.apk"

APK="$ROOT/dist/bummybend-$VERSION-android-arm64.apk"
if [ -n "${BUMMY_KEYSTORE:-}" ]; then
  # the password is read from the environment by apksigner itself: never put it on a command line
  export BUMMY_KEYSTORE_PASS
  "$BT/apksigner" sign --ks "$BUMMY_KEYSTORE" --ks-pass env:BUMMY_KEYSTORE_PASS --ks-key-alias "${BUMMY_KEY_ALIAS:-bummybend}" --out "$APK" "$OUT/aligned.apk"
else
  KS="$ROOT/build/debug.keystore"
  [ -f "$KS" ] || keytool -genkeypair -keystore "$KS" -storepass android -keypass android -alias debug -keyalg RSA -keysize 2048 \
    -validity 10000 -dname "CN=bummybend debug" >/dev/null 2>&1
  "$BT/apksigner" sign --ks "$KS" --ks-pass pass:android --ks-key-alias debug --out "$APK" "$OUT/aligned.apk"
fi
rm -f "$APK.idsig"
"$BT/apksigner" verify "$APK" && echo "built $APK ($(du -h "$APK" | cut -f1))"
