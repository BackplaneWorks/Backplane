#!/bin/bash
# Exercise production views without a hub, hardware, or the desktop session.
set -eo pipefail
cd "$(dirname "$0")/.."
. scripts/lib-bptmp.sh
export BACKPLANE_GPUI_ASSETS="$PWD/assets"
cd native/gpui
bin=$(../../scripts/cargo-q test --offline --bin backplane-gpui --no-run --message-format=json |
    python3 -c 'import sys,json
for line in sys.stdin:
    obj=json.loads(line)
    if obj.get("executable"): print(obj["executable"])
    if obj.get("message", {}).get("level") == "error": print(obj["message"]["rendered"],file=sys.stderr)')
test -x "$bin"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
unset DISPLAY WAYLAND_DISPLAY
export HOME="$root" TMPDIR="$root" XDG_CONFIG_HOME="$root" XDG_CACHE_HOME="$root" BACKPLANE_HOME="$root" BACKPLANE_BOUNDS_TEST=1
for driver in /usr/share/vulkan/icd.d/lvp*.json; do
    if test -f "$driver"; then export VK_DRIVER_FILES="$driver"; break; fi
done
timeout 120s xvfb-run -a -s '-screen 0 1920x3000x24 -nolisten tcp' "$bin" --ignored split_pane_paint_bounds --nocapture
