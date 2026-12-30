#!/bin/bash
# mac-dmg.sh PKG TAG [OUTDIR] uses the complete macOS release directory, leaving the native archive untouched.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
pkg=$(cd "$1" && pwd)
tag=$2
[[ $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[a-z]+(\.[0-9]+)+)?$ ]] || { echo "Invalid tag" >&2; exit 1; }
mkdir -p "${3:-.}"
out=$(cd "${3:-.}" && pwd)/backplane-$tag-darwin-arm64.dmg
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mac="$root/deploy/mac"
python3 -m venv "$tmp/env"
"$tmp/env/bin/pip" install --disable-pip-version-check --only-binary=:all: --require-hashes -r "$mac/dmg-requirements.txt"
swift "$mac/background.swift" "$tmp/background"

# Include new payload files automatically but never embed the archive's thin launcher.
mkdir "$tmp/build"
shopt -s dotglob
for item in "$pkg"/*; do
  [[ ${item##*/} == Backplane.app || ${item##*/} == .DS_Store ]] || ditto "$item" "$tmp/build/${item##*/}"
done
for f in COMMIT silero_vad.onnx backplane-sexcrandr sexcrandr-assets/shaders/pathtrace.wgsl sexcrandr-py/cli.py sexcrandr-lib/libwgpu_native.dylib assets/icons.json kistack/REVISION licenses/README.md; do
  [[ -s "$tmp/build/$f" ]] || { echo "Missing $f" >&2; exit 1; }
done
"$root/scripts/mac-sign-payload.sh" "$tmp/build"
"$root/scripts/mac-app.sh" "$tmp" "$tag" "$tmp/build"
app="$tmp/Backplane.app"
codesign --verify --deep --strict "$app"

notarize() {
  local target=$1 submission=$1
  if [[ -z ${APPLE_NOTARY_KEY_P8_BASE64:-}${APPLE_NOTARY_KEY_ID:-}${APPLE_NOTARY_ISSUER_ID:-} ]]; then return; fi
  : "${MACOS_SIGN_IDENTITY:?Notarization requires Developer ID}" "${APPLE_NOTARY_KEY_ID:?}" "${APPLE_NOTARY_ISSUER_ID:?}" "${APPLE_NOTARY_KEY_P8_BASE64:?}"
  if [[ $target == *.app ]]; then
    submission="$tmp/app.zip"
    ditto -c -k --keepParent "$target" "$submission"
  fi
  (umask 077; printf '%s' "$APPLE_NOTARY_KEY_P8_BASE64" | base64 -D > "$tmp/key.p8")
  xcrun notarytool submit "$submission" --key "$tmp/key.p8" --key-id "$APPLE_NOTARY_KEY_ID" --issuer "$APPLE_NOTARY_ISSUER_ID" --wait
  rm -f "$tmp/key.p8"
  xcrun stapler staple "$target"
  xcrun stapler validate "$target"
  if [[ $target == *.app ]]; then
    spctl --assess --type execute --verbose=4 "$target"
  else
    spctl --assess --type open --context context:primary-signature --verbose=4 "$target"
  fi
}
notarize "$app"
image="$tmp/Backplane.dmg"
"$tmp/env/bin/dmgbuild" -s "$mac/dmg.py" -D "app=$app" -D "background=$tmp/background.png" Backplane "$image"
if [[ -n ${MACOS_SIGN_IDENTITY:-} ]]; then
  codesign --force --timestamp -s "$MACOS_SIGN_IDENTITY" "$image"
else
  codesign --force -s - "$image"
fi
notarize "$image"
codesign --verify --deep --strict "$image"
hdiutil verify "$image"
mv -f "$image" "$out"
echo "$out"
