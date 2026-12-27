#!/bin/sh
# Draw the app icon everywhere from assets/icon/ (the backplane.works mark):
#   backplane.svg          the icon: the mark on #111410
#   backplane-desktop.svg  the desktop entry's icon: the mark on a rounded tile
#   backplane-macos.svg    the macOS app bundle's icon: the mark on an 824 px squircle in a 1024 px canvas
#   mark.svg               the mark alone (Android's layers are vectors of it)
# Writes the iOS app icon, the web's favicons, the desktop/macOS PNGs and the Windows .ico.
# Needs rsvg-convert (or python3 + cairosvg) and ImageMagick; run it after changing the SVGs.
set -eu
cd "$(dirname "$0")/.."
. scripts/lib-bptmp.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
render() {
  if command -v rsvg-convert >/dev/null 2>&1; then
    rsvg-convert -w "$1" -h "$1" "$2" -o "$3"
  else
    python3 -c 'import sys, cairosvg; cairosvg.svg2png(url=sys.argv[2], write_to=sys.argv[3], output_width=int(sys.argv[1]), output_height=int(sys.argv[1]))' "$1" "$2" "$3"
  fi
}
# the iOS icon may have no alpha channel
render 1024 assets/icon/backplane.svg "$tmp/ios.png"
magick "$tmp/ios.png" -alpha off mobile/ios/Backplane/Assets.xcassets/AppIcon.appiconset/icon.png
cp assets/icon/backplane.svg assets/web/favicon.svg
# The in-app header follows the selected theme; launcher icons stay fixed.
sed -e 's/#111410/#ffffff/g' -e 's/#e6e9de/#000000/g' assets/icon/backplane.svg > assets/web/favicon-light.svg
for s in 64 128 256 512; do
  render $s assets/icon/backplane.svg assets/icon/backplane-$s.png
  render $s assets/icon/backplane-desktop.svg assets/icon/backplane-desktop-$s.png
done
# macOS: Backplane.app's icon (scripts/mac-app.sh builds Backplane.icns from it)
render 1024 assets/icon/backplane-macos.svg assets/icon/backplane-macos-1024.png
# Windows: the .exe's icon (resource 1, which the window, the taskbar and Explorer show; native/gpui/build.rs embeds it)
for s in 16 20 24 32 40 48 64 128 256; do render $s assets/icon/backplane-desktop.svg "$tmp/ico-$s.png"; done
magick "$tmp"/ico-16.png "$tmp"/ico-20.png "$tmp"/ico-24.png "$tmp"/ico-32.png "$tmp"/ico-40.png "$tmp"/ico-48.png "$tmp"/ico-64.png "$tmp"/ico-128.png "$tmp"/ico-256.png assets/icon/backplane.ico
ls -la assets/icon mobile/ios/Backplane/Assets.xcassets/AppIcon.appiconset/icon.png assets/web/favicon.svg assets/web/favicon-light.svg
