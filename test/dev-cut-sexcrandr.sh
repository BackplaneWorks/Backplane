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
said=$(scripts/dev-cut.sh "$src" 2>&1); echo "$said"
# an old renderer never goes in without a word: where it is from, its date, and each switch of the hub's and the window's it lacks
grep -q "warning: no photo renderer in $src: this build gets the one of 20" <<< "$said"
grep -q "WARNING: .* does not know --serve" <<< "$said"
grep -q "WARNING: .* does not know BACKPLANE_SEXCRANDR_EMBED" <<< "$said"
build=$GPUI_DEV_DIR/builds/$(cat "$GPUI_DEV_DIR/CURRENT")
test -x "$build/backplane-sexcrandr"
test -d "$build/sexcrandr-assets"
test -d "$build/sexcrandr-lib"
test -f "$build/sexcrandr-py/cli.py"
test -L "$build/sexcrandr-venv/bin/python"
# one that comes with the build and knows both is packed quietly
printf '#!/bin/sh\n# --serve BACKPLANE_SEXCRANDR_EMBED\n' > "$src/backplane-sexcrandr"; chmod +x "$src/backplane-sexcrandr"
cp -r "$bundle"/sexcrandr-{assets,py,lib} "$src/"; echo own > "$src/COMMIT"
said=$(scripts/dev-cut.sh "$src" 2>&1); if grep -i renderer <<< "$said"; then exit 1; fi
# the two switches are still what the hub and the window use
grep -q '"--serve"' native/host/src/agents/sexcrandr/live.rs
grep -q '"BACKPLANE_SEXCRANDR_EMBED"' native/gpui/src/viewers/studio.rs
echo ok
