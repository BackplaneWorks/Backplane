#!/bin/sh
# Shots of every setup step (Welcome .. Done) on a blank temp home: stand-in agents, loopback, an isolated Xvfb display (never :0), llvmpipe.
# usage: desktop-setup-shot.sh HUB_BIN CLIENT_BIN [OUTDIR]   (THEMES="dark light", STEPS="welcome .. done", SIZE=1440x900, GPUI_DISP=73, ASSETS=client assets dir, XVFB=dir holding usr/bin/Xvfb)
# -> OUTDIR/setup-<theme>-<step>.png and the client's log. Nothing here touches ~/.backplane* or the person's display.
set -eu
HUB=$1; CLIENT=$2; OUT=${3:-/tmp/bp-setup-shots}; THEMES=${THEMES:-dark light}; SIZE=${SIZE:-1440x900}
D=${GPUI_DISP:-73}; DISP=:$D; PORT=${PORT:-3851}
XR=${XVFB:-/tmp/xvfb-root}; XV=$(command -v Xvfb || echo "$XR/usr/bin/Xvfb")
[ -x "$HUB" ] && [ -x "$CLIENT" ] || { echo "usage: $0 HUB_BIN CLIENT_BIN [OUTDIR]"; exit 2; }
[ -x "$XV" ] || { echo "no Xvfb: apt-get download xvfb && dpkg -x xvfb_*.deb $XR"; exit 2; }
[ "$DISP" != ":0" ] && [ ! -e /tmp/.X11-unix/X$D ] || { echo "display $DISP is in use"; exit 2; }
ROOT=$(cd "$(dirname "$0")/.." && pwd)
R=$(mktemp -d /tmp/bp-setup.XXXXXX); mkdir -p "$OUT" $R/bin $R/fake/.cache
printf '#!/bin/sh\nexec %s %s "$@"\n' "$(command -v bun)" "$ROOT/test/tools/claude_standin.ts" > $R/bin/claude
for n in codex grok muse agy opencode pi omp; do printf '#!/bin/sh\nexit 1\n' > $R/bin/$n; done; chmod +x $R/bin/*
STEPS=${STEPS:-welcome agents tools uber alwayson project done}
cleanup() { for p in $(cat $R/*.pid 2>/dev/null); do kill $p 2>/dev/null || true; done; sleep 1; [ -n "${KEEP:-}" ] || rm -rf $R; }
trap cleanup EXIT INT TERM
export LC_ALL=C BACKPLANE_AGENTS=$R/bin BACKPLANE_NO_UPDATE=1 HOME=$R/fake XDG_CACHE_HOME=$R/fake/.cache XDG_CONFIG_HOME=$R/fake/.config XDG_DATA_HOME=$R/fake/.local
LD_LIBRARY_PATH=$XR/usr/lib/x86_64-linux-gnu $XV $DISP -screen 0 ${SIZE}x24 -nolisten tcp -xkbdir /usr/share/X11/xkb > $R/xvfb.log 2>&1 & echo $! > $R/xvfb.pid
printf 'ipc-socket %s/run/i3.sock\nfont pango:monospace 8\nnew_window none\ndefault_border none\nhide_edge_borders both\n' $R > $R/i3.conf
mkdir -p $R/run; chmod 700 $R/run; sleep 1; XDG_RUNTIME_DIR=$R/run DISPLAY=$DISP i3 -c $R/i3.conf > $R/i3.log 2>&1 & echo $! > $R/i3.pid
# one hub and client per step: the home names the step (onboard.step), so setup opens on it with no scripted input
for t in $THEMES; do for st in $STEPS; do
  rm -rf $R/home; mkdir -p $R/home
  printf '{"$":"SettingSet","key":"onboard.step","value":"%s","at":%s}\n' $st $(date +%s) > $R/home/events.jsonl
  nice -n 19 "$HUB" --home $R/home --port $PORT --host 127.0.0.1 --no-tailscale --foreground > $R/hub.log 2>&1 & HP=$!; echo $HP > $R/hub.pid
  for k in $(seq 1 30); do curl -s -m1 -o /dev/null http://127.0.0.1:$PORT/hello && [ -s $R/home/token ] && break; sleep 0.5; done
  env DISPLAY=$DISP VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json LP_NUM_THREADS=2 BACKPLANE_GPUI_METRICS=1 ${ASSETS:+BACKPLANE_GPUI_ASSETS=$ASSETS} nice -n 19 "$CLIENT" --url http://127.0.0.1:$PORT --token-file $R/home/token \
    --exit-after 30 --theme $t > "$OUT/setup-$t-$st.log" 2>&1 & CP=$!; echo $CP > $R/client.pid
  # the checks (onboard.check) answer within a few seconds; then the step is drawn as a person first sees it
  for k in $(seq 1 30); do grep -q '"rpc_reply":"onboard.check"' "$OUT/setup-$t-$st.log" && break; sleep 0.5; done; sleep ${SETTLE:-3}
  DISPLAY=$DISP import -window root "$OUT/setup-$t-$st.png"; echo "$OUT/setup-$t-$st.png"
  kill $CP $HP 2>/dev/null || true; wait $CP $HP 2>/dev/null || true
done; done
