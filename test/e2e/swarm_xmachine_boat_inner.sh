#!/bin/bash
# Runs on a Boat box, from the repo root (started by test/e2e/boat-swarm-xmachine-job.sh): builds the hub and the desktop client from this
# tree, then runs the live two-hub swarm (test/e2e/swarm_xmachine_two_hub.py) with both clients' pictures. Everything it writes is under
# out/swarm-xmachine/, which the job brings back.
set -u
[ -n "${CI:-}" ] || { echo "swarm_xmachine_boat_inner.sh: runs on a Boat box (through test/e2e/boat-swarm-xmachine-job.sh), not here" >&2; exit 3; }
O=$PWD/out/swarm-xmachine; mkdir -p "$O"
need() { command -v "$1" >/dev/null 2>&1; }
PK="xvfb i3 imagemagick x11-xserver-utils x11-utils mesa-vulkan-drivers"
if ! need Xvfb || ! need i3 || ! need import; then
  ap() { sudo -n env DEBIAN_FRONTEND=noninteractive apt-get "$@"; }
  # (a box keeps its disk between jobs: one whose last install was cut short is mended first, then asked again)
  (ap update -qq --allow-releaseinfo-change; ap install -y -qq $PK || { sudo -n dpkg --configure -a; ap -y --fix-broken install; ap install -y $PK; }) > "$O/apt.log" 2>&1
  need Xvfb && need i3 || { tail -25 "$O/apt.log"; echo "inner: apt install failed (see apt.log): no desktop pictures"; }
fi
[ -d tools/browser/node_modules/playwright-core ] || (cd tools/browser && bun install --frozen-lockfile) > "$O/bun-install.log" 2>&1 || echo "inner: playwright-core did not install (see bun-install.log): no web pictures"
echo "inner: tools Xvfb=$(need Xvfb && echo yes || echo no) i3=$(need i3 && echo yes || echo no) import=$(need import && echo yes || echo no) chrome=$(need google-chrome && echo yes || echo no) playwright=$([ -d tools/browser/node_modules/playwright-core ] && echo yes || echo no); $(nproc) cpus; $(free -g | sed -n 2p)"
# the hub, then the client: one heavy rustc at a time on a 16 GiB box
(cd native/host && BP_NO_BOAT=1 ../../scripts/cargo-q build --offline -j 1 --bin backplane-hub) > "$O/build-hub.log" 2>&1 || { tail -30 "$O/build-hub.log"; echo "inner: the hub did not build"; exit 2; }
HUB=$(ls -t "${CARGO_TARGET_DIR:-native/host/target}"/debug/backplane-hub native/host/target/debug/backplane-hub 2>/dev/null | head -1)
[ -x "$HUB" ] || { echo "inner: no hub binary"; exit 2; }
echo "inner: hub $HUB ($(stat -c %s "$HUB") bytes)"
GPUI=
if need Xvfb && need i3; then
  (cd native/gpui && BP_NO_BOAT=1 ../../scripts/cargo-q build --offline -j 2 --bin backplane-gpui) > "$O/build-gpui.log" 2>&1 || { tail -30 "$O/build-gpui.log"; echo "inner: the client did not build: no desktop pictures"; }
  GPUI=$(ls -t "${CARGO_TARGET_DIR:-native/gpui/target}"/debug/backplane-gpui native/gpui/target/debug/backplane-gpui 2>/dev/null | head -1)
  [ -x "${GPUI:-}" ] && echo "inner: client $GPUI ($(stat -c %s "$GPUI") bytes)" || GPUI=
fi
if [ -n "$GPUI" ]; then python3 -I test/e2e/swarm_xmachine_two_hub.py "$HUB" "$O" "$GPUI" "$PWD/assets"; else python3 -I test/e2e/swarm_xmachine_two_hub.py "$HUB" "$O"; fi
rc=$?
echo "inner: swarm_xmachine_two_hub.py exit $rc; pictures: $(ls "$O"/*.png 2>/dev/null | wc -l)"
exit $rc
