#!/bin/sh
# mac-app.sh DIR VERSION [PAYLOAD]: Backplane.app in DIR, the app deploy/install.sh.in puts in ~/Applications (docs/install.md). Its program is
# deploy/mac/launcher.c, which execs the client of the build the guard runs (<prefix>/CURRENT), so the app outlives updates unchanged.
# Info.plist: works.backplane.gpui (the helpers are works.backplane.gpui.helper*, scripts/cef-mac-helpers.sh), VERSION (the tag without its v),
# macOS 13 or later, arm64, the usage descriptions macOS shows in its privacy prompts; the icon is assets/icon/backplane-macos-1024.png as an .icns.
# Signs with Developer ID Application (--options runtime --timestamp --entitlements) when MACOS_SIGN_IDENTITY is set; otherwise ad-hoc (codesign -s -) for local dev. macOS only (clang, sips, iconutil, codesign).
set -eu
D=$1; V=${2#v}; R=$(cd "$(dirname "$0")/.." && pwd)
A="$D/Backplane.app/Contents"; rm -rf "$D/Backplane.app"; mkdir -p "$A/MacOS" "$A/Resources"
clang -O2 -arch arm64 -mmacosx-version-min=13.0 -fobjc-arc -framework Foundation -framework CoreFoundation -o "$A/MacOS/Backplane" "$R/deploy/mac/launcher.c" "$R/deploy/mac/bootstrap.m"
# the icon: every size iconutil takes, from the native 1024 px macOS squircle icon (assets/icon/backplane-macos.svg)
src="$R/assets/icon/backplane-macos-1024.png"; t=$(mktemp -d); s="$t/Backplane.iconset"; mkdir "$s"
for n in 16 32 128 256 512; do
  sips -z $n $n "$src" --out "$s/icon_${n}x${n}.png" >/dev/null
  sips -z $((n * 2)) $((n * 2)) "$src" --out "$s/icon_${n}x${n}@2x.png" >/dev/null
done
iconutil -c icns "$s" -o "$A/Resources/Backplane.icns"; rm -rf "$t"
cat > "$A/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Backplane</string>
<key>CFBundleIdentifier</key><string>works.backplane.gpui</string>
<key>CFBundleName</key><string>Backplane</string>
<key>CFBundleDisplayName</key><string>Backplane</string>
<key>CFBundleIconFile</key><string>Backplane</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
<key>CFBundleShortVersionString</key><string>${V%%-*}</string>
<key>CFBundleVersion</key><string>${V%%-*}</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
<key>LSArchitecturePriority</key><array><string>arm64</string></array>
<key>LSRequiresNativeExecution</key><true/>
<key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSSupportsAutomaticGraphicsSwitching</key><true/>
<key>CFBundleURLTypes</key><array><dict><key>CFBundleURLName</key><string>Pairing</string><key>CFBundleURLSchemes</key><array><string>backplane</string></array></dict></array>
<key>NSDocumentsFolderUsageDescription</key><string>Backplane opens your projects in your Documents folder.</string>
<key>NSDesktopFolderUsageDescription</key><string>Backplane opens your projects on your Desktop.</string>
<key>NSDownloadsFolderUsageDescription</key><string>Backplane opens your projects and the files you download in your Downloads folder.</string>
<key>NSRemovableVolumesUsageDescription</key><string>Backplane opens your projects on removable drives.</string>
<key>NSNetworkVolumesUsageDescription</key><string>Backplane opens your projects on network drives.</string>
<key>NSMicrophoneUsageDescription</key><string>Backplane listens to your voice when you dictate a message.</string>
</dict></plist>
P
if [ -n "${3:-}" ]; then
  mv "$3" "$A/Resources/build"
  printf '%s\n' "$2" > "$A/Resources/build-tag"
fi
plutil -lint "$A/Info.plist" >/dev/null
if [ -n "${MACOS_SIGN_IDENTITY:-}" ]; then
  ent="${MACOS_ENTITLEMENTS:-$R/deploy/mac/entitlements.plist}"
  [ -f "$ent" ] || { echo "mac-app: missing entitlements plist at $ent" >&2; exit 1; }
  codesign --force --options runtime --timestamp --entitlements "$ent" -s "$MACOS_SIGN_IDENTITY" "$D/Backplane.app"
else
  codesign --force -s - "$D/Backplane.app"
fi
