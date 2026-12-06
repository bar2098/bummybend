#!/usr/bin/env bash
# For machines with no GPU (CI runners): a software Vulkan for Windows, so bummybend.exe's GPU work can run.
#
#   desktop/package/windows-vulkan.sh OUTDIR
#
# Puts three files in OUTDIR, from pinned releases checked against their SHA-256:
#   vulkan-1.dll                           the Vulkan loader (LunarG's Vulkan runtime)
#   vulkan_lvp.dll, lvp_icd.x86_64.json    Mesa's CPU driver "lavapipe" (mesa-dist-win build)
# To use them: OUTDIR on PATH, and VK_DRIVER_FILES set to the full path of lvp_icd.x86_64.json.
# Nothing here is shipped: a PC with a graphics driver has both parts already.
set -euo pipefail
OUT="$1"
MESA=26.2.6
MESA_SUM=b2e00615feaba45942343c265cc8c5f576142ca682c1ac6661922d4b72492877
VKRT=1.4.363.0
VKRT_SUM=a25a927aa8b9f0371048f1861cf88ac3b9bc9b1fb332c42d897c8ab32695769a
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
fetch() {   # URL, its SHA-256, where to keep it
  curl -fL --retry 3 -o "$3" "$1"
  local got
  if command -v sha256sum >/dev/null; then got="$(sha256sum "$3" | cut -d' ' -f1)"; else got="$(shasum -a 256 "$3" | cut -d' ' -f1)"; fi
  [ "$got" = "$2" ] || { echo "$1 does not match its checksum (got $got)"; exit 1; }
}
fetch "https://github.com/pal1000/mesa-dist-win/releases/download/$MESA/mesa3d-$MESA-release-msvc.7z" "$MESA_SUM" "$TMP/mesa.7z"
fetch "https://sdk.lunarg.com/sdk/download/$VKRT/windows/VulkanRT-X64-$VKRT-Components.zip" "$VKRT_SUM" "$TMP/vkrt.zip"
mkdir -p "$OUT"
7z e -y -o"$OUT" "$TMP/mesa.7z" x64/vulkan_lvp.dll x64/lvp_icd.x86_64.json > /dev/null
7z e -y -o"$OUT" "$TMP/vkrt.zip" "VulkanRT-X64-$VKRT-Components/x64/vulkan-1.dll" > /dev/null
for f in vulkan-1.dll vulkan_lvp.dll lvp_icd.x86_64.json; do [ -s "$OUT/$f" ] || { echo "$f is missing from the downloads"; exit 1; }; done
echo "software Vulkan (Mesa $MESA lavapipe, loader $VKRT) -> $OUT"
