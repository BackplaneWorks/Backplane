#!/bin/sh
# stage-assets.sh SOURCE_ASSETS PACKAGE_DIR (also overlays an older bare-test archive).
set -eu
dest=${2:?expected a package directory}/assets
mkdir -p "$dest"
cp -R "$1/." "$dest/"
# art.rs embeds JetBrains Mono everywhere and Noto Sans CJK JP on Linux.
# Keep notices and source metadata. Don't follow links in custom dev assets.
find "$dest" \( -path '*/fonts/noto-sans-cjk-jp/*.otf' -o -path '*/fonts/jetbrains-mono/*.ttf' \) -type f -exec rm -f {} +
