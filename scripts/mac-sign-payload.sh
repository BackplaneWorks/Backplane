#!/bin/bash
# Sign from the leaves in. Both the thin archive and the standalone app use this layout.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
ent=${MACOS_ENTITLEMENTS:-$root/deploy/mac/entitlements.plist}
cd "$1"
sign_code() {
  local item=$1
  shift
  if [[ -n ${MACOS_SIGN_IDENTITY:-} ]]; then
    codesign --force --options runtime --timestamp -s "$MACOS_SIGN_IDENTITY" "$@" "$item"
  else
    codesign --force -s - "$item"
  fi
  codesign --verify --deep --strict "$item"
}
fw="Chromium Embedded Framework.framework"
while IFS= read -r -d '' lib; do sign_code "$lib"; done < <(find "$fw" -type f -name '*.dylib' -print0)
sign_code "$fw"
if [[ -d sexcrandr-lib ]]; then
  while IFS= read -r -d '' lib; do sign_code "$lib"; done < <(find sexcrandr-lib -type f -name '*.dylib' -print0)
fi
for suffix in "" " (GPU)" " (Renderer)" " (Plugin)" " (Alerts)"; do
  sign_code "Backplane Helper$suffix.app" --entitlements "$ent"
done
for bin in backplane backplane-hub backplane-gpui backplane-voice backplane-browser backplane-step2glb backplane-sexcrandr; do
  sign_code "$bin" --entitlements "$ent"
done
