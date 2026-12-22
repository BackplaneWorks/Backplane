#!/bin/bash
# Exercise the atomic Linux dev cut without a GPU or a live app.
set -eu
cd "$(dirname "$0")/.."
. scripts/lib-bptmp.sh
export GPUI_DEV_DIR
GPUI_DEV_DIR=$(mktemp -d)
trap 'rm -rf "${GPUI_DEV_DIR:?}"' EXIT
unset SEXCRANDR_BUNDLE
src=$GPUI_DEV_DIR/input
bundle=$GPUI_DEV_DIR/sexcrandr
mkdir "$src" "$bundle"
for f in backplane backplane-gpui backplane-hub; do cp /usr/bin/true "$src/$f"; done
echo plain > "$src/COMMIT"
scripts/dev-cut.sh "$src"
first=$(cat "$GPUI_DEV_DIR/CURRENT")
test ! -e "$GPUI_DEV_DIR/builds/$first/backplane-sexcrandr"
cp /usr/bin/true "$bundle/backplane-sexcrandr"
if scripts/dev-cut.sh "$src"; then exit 1; fi
test "$(cat "$GPUI_DEV_DIR/CURRENT")" = "$first"
mkdir -p "$bundle"/sexcrandr-{assets,py,lib,venv/bin}
touch "$bundle/sexcrandr-py/cli.py"
ln -s /usr/bin/true "$bundle/sexcrandr-venv/bin/python"
echo studio > "$src/COMMIT"
scripts/dev-cut.sh "$src"
build=$GPUI_DEV_DIR/builds/$(cat "$GPUI_DEV_DIR/CURRENT")
test -x "$build/backplane-sexcrandr"
test -d "$build/sexcrandr-assets"
test -d "$build/sexcrandr-lib"
test -f "$build/sexcrandr-py/cli.py"
test -L "$build/sexcrandr-venv/bin/python"
