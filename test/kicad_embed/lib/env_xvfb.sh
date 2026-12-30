#!/bin/bash
# Shared Xvfb + i3 + BP_TMP + process-group environment for test/kicad_embed/*.sh.
# Obeys AGENTS.md: temp space in $BP_TMP (never /tmp), stand-in agents only, one KiCad at a time,
# and cleanup strictly via captured PIDs / own-group.sh.

KEMBED_LIB=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$KEMBED_LIB/../../.." && pwd)

# shellcheck source=../../../scripts/lib-bptmp.sh
. "$REPO_ROOT/scripts/lib-bptmp.sh"
# shellcheck source=../../e2e/lib/own-group.sh
. "$REPO_ROOT/test/e2e/lib/own-group.sh"
# shellcheck source=gpu_display.sh
. "$KEMBED_LIB/gpu_display.sh"

REAL_HOME="$HOME"
EMBED_MODE=${EMBED_MODE:-spike}

# bun, found here rather than trusted to the caller's PATH (a work runner's shell had none: two Linux runs died mid-suite at
# their first hub RPC, Nov 14): PATH, then ~/.bun/bin. Its directory goes first on PATH so the suites' own `bun` calls find it.
# Not found: any use fails the suite with the reason (never a skip, never a "command not found" halfway through).
BUN_BIN=$(command -v bun 2>/dev/null || true)
[ -n "$BUN_BIN" ] || { [ -x "$REAL_HOME/.bun/bin/bun" ] && BUN_BIN="$REAL_HOME/.bun/bin/bun"; }
if [ -n "$BUN_BIN" ]; then
  PATH="$(dirname "$BUN_BIN"):$PATH"; export PATH BUN_BIN
  echo "ENV bun: $BUN_BIN" >&2
else
  echo "ENV bun: not found (PATH, $REAL_HOME/.bun/bin)" >&2
  bun() { echo "FAIL bun is needed and was not found (looked on PATH and in $REAL_HOME/.bun/bin)" >&2; exit 1; }
fi

# The fork KiCad the hub pins (native/host/src/kicad/install.rs, LINUX's version): its managed install sits in <hub home>/kicad/<version>.
kembed_pinned_version() { sed -n 's/^pub const LINUX: Package = Package { platform: "linux-x86_64", version: "\([^"]*\)".*/\1/p' "$REPO_ROOT/native/host/src/kicad/install.rs" | head -1; }
kembed_is_fork() { [ -x "$1" ] && grep -qa 'kiapi.backplane.embed' "$(dirname "$1")/../share/backplane/api.desc" 2>/dev/null; }
OUT=${OUT:-$(mktemp -d "$BP_TMP/bp-kembed.XXXXXX")}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)

# Discover Backplane client, hub, and assets when not explicitly passed.
# Prefer the worktree's own built target/fast binaries first so local edits are tested.
discover_bins() {
  local cur_name cur_dir main_git
  [ -z "${CLIENT_BIN:-}" ] && [ -x "$REPO_ROOT/native/gpui/target/fast/backplane-gpui" ] && CLIENT_BIN="$REPO_ROOT/native/gpui/target/fast/backplane-gpui"
  [ -z "${HUB_BIN:-}" ] && [ -x "$REPO_ROOT/native/host/target/fast/backplane-hub" ] && HUB_BIN="$REPO_ROOT/native/host/target/fast/backplane-hub"
  if [ -z "${CLIENT_BIN:-}" ] || [ -z "${HUB_BIN:-}" ]; then
    if [ -f "$REAL_HOME/.backplane-gpui-dev/CURRENT" ]; then
      cur_name=$(cat "$REAL_HOME/.backplane-gpui-dev/CURRENT" 2>/dev/null || true)
      cur_dir="$REAL_HOME/.backplane-gpui-dev/builds/$cur_name"
      [ -z "${CLIENT_BIN:-}" ] && [ -x "$cur_dir/backplane-gpui" ] && CLIENT_BIN="$cur_dir/backplane-gpui"
      [ -z "${HUB_BIN:-}" ] && [ -x "$cur_dir/backplane-hub" ] && HUB_BIN="$cur_dir/backplane-hub"
      [ -z "${ASSETS_DIR:-}" ] && [ -d "$cur_dir/assets" ] && ASSETS_DIR="$cur_dir/assets"
    fi
  fi
  main_git=$(dirname "$(git -C "$REPO_ROOT" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || echo "$REPO_ROOT/.git")")
  [ -z "${ASSETS_DIR:-}" ] && [ -d "$REPO_ROOT/assets" ] && ASSETS_DIR="$REPO_ROOT/assets"
  [ -z "${ASSETS_DIR:-}" ] && [ -d "$main_git/assets" ] && ASSETS_DIR="$main_git/assets"
  export CLIENT_BIN HUB_BIN ASSETS_DIR
}

discover_kicad() {
  if [ "$EMBED_MODE" = "stock" ]; then
    KICAD_BIN=${KICAD_BIN:-${BACKPLANE_KICAD_BIN:-/usr/bin/kicad}}
    [ -x "$KICAD_BIN" ] || KICAD_BIN=$(command -v kicad || true)
    KICAD_CLI=${BACKPLANE_KICAD_CLI:-/usr/bin/kicad-cli}
    [ -x "$KICAD_CLI" ] || KICAD_CLI=$(command -v kicad-cli || true)
  elif [ "$EMBED_MODE" = "fork" ]; then
    # in order: KICAD_BIN or BACKPLANE_KICAD_BIN (asked for), the kicad beside BACKPLANE_KICAD_CLI (what an agent's shell is
    # given: the hub's runtime), the hub's pinned version in a hub home ($BACKPLANE_HOME, ~/.backplane*/home, ~/.local/share/backplane),
    # then the newest fork there. Said which and why; none found is a FAIL with the places looked (a skip hid three lost runs).
    local how="" cand pin
    if [ -n "${KICAD_BIN:-}" ]; then how="KICAD_BIN"
    elif [ -n "${BACKPLANE_KICAD_BIN:-}" ]; then KICAD_BIN="$BACKPLANE_KICAD_BIN"; how="BACKPLANE_KICAD_BIN"
    elif [ -n "${BACKPLANE_KICAD_CLI:-}" ] && kembed_is_fork "$(dirname "$BACKPLANE_KICAD_CLI")/kicad"; then
      KICAD_BIN="$(dirname "$BACKPLANE_KICAD_CLI")/kicad"; how="beside BACKPLANE_KICAD_CLI"
    else
      pin=$(kembed_pinned_version)
      local homes=("${BACKPLANE_HOME:-}" "$REAL_HOME"/.backplane*/home "$REAL_HOME/.local/share/backplane")
      for cand in "${homes[@]}"; do
        [ -n "$cand" ] && [ -n "$pin" ] && kembed_is_fork "$cand/kicad/$pin/bin/kicad" && { KICAD_BIN="$cand/kicad/$pin/bin/kicad"; how="the hub's pinned $pin"; break; }
      done
      if [ -z "${KICAD_BIN:-}" ]; then
        for cand in $(ls -1dr "${homes[@]/%//kicad/10.99.0-bp.*/bin/kicad}" 2>/dev/null || true); do
          kembed_is_fork "$cand" && { KICAD_BIN="$cand"; how="newest fork found (pinned ${pin:-?} not installed)"; break; }
        done
      fi
    fi
    if [ -z "${KICAD_BIN:-}" ] || [ ! -x "$KICAD_BIN" ]; then
      echo "FAIL EMBED_MODE=fork needs Backplane's fork KiCad (--embedded) and none was found: KICAD_BIN/BACKPLANE_KICAD_BIN unset or not executable (${KICAD_BIN:-}), nothing beside BACKPLANE_KICAD_CLI (${BACKPLANE_KICAD_CLI:-unset}), no $(kembed_pinned_version) or other 10.99.0-bp.* fork under \$BACKPLANE_HOME, ~/.backplane*/home or ~/.local/share/backplane" >&2
      exit 1
    fi
    echo "ENV kicad (fork): $KICAD_BIN ($how)" >&2
    # the cli beside the KiCad asked for: the hub takes the GUI kicad from beside its cli, and an agent's shell exports BACKPLANE_KICAD_CLI
    # for the runtime the person runs (a "bp.12" run was bp.11 through it)
    if [ -x "$(dirname "$KICAD_BIN")/kicad-cli" ]; then KICAD_CLI="$(dirname "$KICAD_BIN")/kicad-cli"; else KICAD_CLI=${BACKPLANE_KICAD_CLI:-$(dirname "$KICAD_BIN")/kicad-cli}; fi
  else
    KICAD_CLI=${BACKPLANE_KICAD_CLI:-$REAL_HOME/.local/bin/kicad-cli}
    [ -x "$KICAD_CLI" ] || KICAD_CLI=$(command -v kicad-cli || true)
    if [ -z "${KICAD_BIN:-}" ]; then
      if [ -n "${BACKPLANE_KICAD_BIN:-}" ]; then
        KICAD_BIN="$BACKPLANE_KICAD_BIN"
      elif [ -x /usr/bin/kicad ]; then
        KICAD_BIN=/usr/bin/kicad
      else
        KICAD_BIN=$(command -v kicad || true)
      fi
    fi
  fi
  KICAD_DIR=$(dirname "$(readlink -f "$KICAD_BIN" 2>/dev/null || echo "$KICAD_BIN")")
  PCBNEW_BIN=${PCBNEW_BIN:-$KICAD_DIR/pcbnew}
  [ -x "$PCBNEW_BIN" ] || PCBNEW_BIN=$(command -v pcbnew || true)
  EESCHEMA_BIN=${EESCHEMA_BIN:-$KICAD_DIR/eeschema}
  [ -x "$EESCHEMA_BIN" ] || EESCHEMA_BIN=$(command -v eeschema || true)
  export KICAD_CLI KICAD_BIN PCBNEW_BIN EESCHEMA_BIN
}

free_port() {
  python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()'
}

KEMBED_PIDS=()
track_pid() { KEMBED_PIDS+=("$1"); }

stop_pid() {
  local p=$1
  [ -n "$p" ] || return 0
  kill -TERM "$p" 2>/dev/null || true
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    kill -0 "$p" 2>/dev/null || return 0
    sleep 0.15
  done
  kill -KILL "$p" 2>/dev/null || true
}

# Every process of this run, found by what proves it is the run's: its XDG_RUNTIME_DIR or HOME under $OUT (the GPU display's headless
# GNOME session and everything its buses start: gvfs, ibus, evolution, goa, portals, at-spi; they are not in our process groups), or
# $OUT on its command line (i3, the hub). Then the document portal's FUSE mount under it. Never anything outside $OUT.
sweep_out_dir() {
  local dir=$1 p e pids=()
  [ -n "$dir" ] && [ -d "$dir" ] || return 0
  for p in $(ls /proc | grep -E '^[0-9]+$'); do
    [ "$p" = "$$" ] && continue
    # (the shell itself opens /proc/$p/environ: its "Permission denied" goes to the braces' stderr, not tr's)
    e=$({ tr '\0' '\n' < /proc/$p/environ; } 2>/dev/null | grep -aE "^(XDG_RUNTIME_DIR|HOME)=$dir/" | head -1)
    if [ -n "$e" ] || { tr '\0' ' ' < /proc/$p/cmdline; } 2>/dev/null | grep -aqF "$dir/"; then pids+=("$p"); fi
  done
  if [ "${#pids[@]}" -gt 0 ]; then
    kill -TERM "${pids[@]}" 2>/dev/null; sleep 1
    for p in "${pids[@]}"; do [ -d /proc/$p ] && kill -KILL "$p" 2>/dev/null; done
  fi
  local m; for m in $(awk -v d="$dir/" 'index($2, d) == 1 {print $2}' /proc/mounts 2>/dev/null); do fusermount3 -u -z "$m" 2>/dev/null || fusermount -u -z "$m" 2>/dev/null; done
  return 0
}
# A watcher outside the run's process groups: when the run's shell is gone (a normal exit, a signal, or a SIGKILL that skips every trap,
# as a cancelled job's does) it sweeps $OUT. Nov 16: a cancelled real_use run left its headless GNOME session up (26 processes, 16 of the
# user's 128 inotify instances) and KiCads elsewhere failed with "Unable to create inotify instance".
start_out_reaper() {
  local me=$$ dir=$OUT
  ( setsid bash -c "$(declare -f sweep_out_dir); while kill -0 $me 2>/dev/null; do sleep 2; done; sweep_out_dir '$dir'" >/dev/null 2>&1 & )
}
[ "${KEMBED_NO_REAPER:-0}" = 1 ] || start_out_reaper

kembed_cleanup() {
  local rc=$?
  set +e
  local p
  for p in "${KEMBED_PIDS[@]}"; do
    kill -CONT "$p" 2>/dev/null || true
    kill -TERM "$p" 2>/dev/null || true
  done
  sleep 0.4
  for p in "${KEMBED_PIDS[@]}"; do
    kill -KILL "$p" 2>/dev/null || true
  done
  own_stop || true
  sweep_out_dir "$OUT"
  exit "$rc"
}
trap kembed_cleanup EXIT INT TERM

# The client's memory, every e2e on this lib: a sampler finds the client of this run (its --token-file under $OUT) and writes
# "<ms since it started> <RSS MB>" to $OUT/rss.txt every 500 ms. Past RSS_KILL_MB (default 6144) it kills the client at once, so a runaway
# client fails its suite instead of taking the machine (a client grew to 45 GB in 3 min on Nov 13 and the OOM killer took the hub's
# whole scope with it); it is killed too when it grows more than 1 GB within 5 s (that one grew about 300 MB/s). finish_suite checks the peak against RSS_MAX_MB (default 2048) and the growth from the run's first minute to its end
# against RSS_GROWTH_MB (default 768).
rss_watch() {
  set +e +u +o pipefail  # runs in the background of suites with set -euo pipefail: a pgrep that finds nothing yet must not end it
  local p= t0 r; local -a hist=()
  for _ in $(seq 1500); do p=$(pgrep -f -- "--token-file $OUT/home/token" 2>/dev/null | head -1); [ -n "$p" ] && break; sleep 0.2; done
  [ -n "$p" ] || return 0
  t0=$(date +%s%3N)
  while kill -0 "$p" 2>/dev/null; do
    r=$(awk '/^VmRSS/{print int($2/1024)}' "/proc/$p/status" 2>/dev/null) || break
    [ -n "$r" ] || break
    echo "$(( $(date +%s%3N) - t0 )) $r" >> "$OUT/rss.txt"
    if [ "$r" -gt "${RSS_KILL_MB:-6144}" ]; then echo "RSS_KILLED client $p at $r MB" >> "$OUT/rss.txt"; kill -KILL "$p" 2>/dev/null; break; fi
    # a runaway is killed by its rate too, before its size takes the run's KiCad or the machine with it: more than 1 GB up within 5 s
    hist+=("$r"); [ "${#hist[@]}" -gt 10 ] && hist=("${hist[@]:1}")
    if [ "${#hist[@]}" -ge 10 ] && [ $(( r - hist[0] )) -gt 1024 ]; then echo "RSS_KILLED client $p at $r MB (+$(( r - hist[0] )) MB in 5 s)" >> "$OUT/rss.txt"; kill -KILL "$p" 2>/dev/null; break; fi
    sleep 0.5
  done
}
rss_watch </dev/null >/dev/null 2>&1 &
track_pid $!
rss_verdict() {
  [ -s "$OUT/rss.txt" ] || return 0
  python3 - "$OUT/rss.txt" "${RSS_MAX_MB:-2048}" "${RSS_GROWTH_MB:-768}" <<'PYR'
import sys
rows = []; killed = False
for l in open(sys.argv[1]):
    if l.startswith("RSS_KILLED"): killed = True; continue
    a = l.split()
    if len(a) == 2: rows.append((int(a[0]), int(a[1])))
cap, grow = int(sys.argv[2]), int(sys.argv[3])
peak = max(r for _, r in rows)
early = [r for t, r in rows if t >= 60000][:1] or [rows[0][1]]
end = rows[-1][1]
print("peak=%d first_min=%d end=%d samples=%d%s" % (peak, early[0], end, len(rows), " KILLED" if killed else ""))
print(1 if peak <= cap and not killed else 0, 1 if end - early[0] <= grow else 0)
PYR
}

# Isolate HOME, XDG_*, and TMPDIR under $OUT (short path in $BP_TMP so unix sockets stay <108 chars).
init_isolated_dirs() {
  rm -rf "$OUT/home" "$OUT/fh" "$OUT/proj" "$OUT/origin.git" "$OUT/bin" "$OUT/run" "$OUT/tmp" "$OUT/shots"
  mkdir -p "$OUT/home" "$OUT/fh/.config" "$OUT/fh/.cache" "$OUT/fh/.local/share" "$OUT/proj" "$OUT/bin" "$OUT/shots"
  mkdir -p -m 700 "$OUT/run" "$OUT/tmp"
  export HOME="$OUT/fh"
  export XDG_CONFIG_HOME="$OUT/fh/.config"
  export XDG_CACHE_HOME="$OUT/fh/.cache"
  export XDG_DATA_HOME="$OUT/fh/.local/share"
  export XDG_RUNTIME_DIR="$OUT/run"
  export TMPDIR="$OUT/tmp"
  export LC_ALL=C
}

start_xvfb_and_wm() {
  local xv="" xvb="" xld="" d icd
  for cand in "${XVFB_ROOT:-}" "/home/h/.local/xvfb-root" "/home/h/.cache/xvfb-root"; do
    if [ -n "$cand" ] && [ -x "$cand/usr/bin/Xvfb" ]; then xv="$cand"; break; fi
  done
  if [ -n "$xv" ]; then
    xvb="$xv/usr/bin/Xvfb"
    xld="$xv/usr/lib/x86_64-linux-gnu"
  else
    xvb=$(command -v Xvfb)
  fi
  # REAL_HARDWARE=1: a private display the GPU draws (lib/gpu_display.sh); Xvfb has none. KEMBED_XVFB=1 keeps Xvfb.
  # KEMBED_DISPLAY=:N: a display that is already there (a real desktop session, its own window manager: KEMBED_WM=none), not a private one
  if [ -n "${KEMBED_DISPLAY:-}" ]; then
    DISP=$KEMBED_DISPLAY; export DISPLAY="$DISP"
  elif [ "${REAL_HARDWARE:-0}" = "1" ] && [ "${KEMBED_XVFB:-0}" != "1" ] && gpu_display_available; then
    start_gpu_display || return 1
  else
  d=$((520 + $$ % 200))
  while [ -e "/tmp/.X11-unix/X$d" ] || [ -e "/tmp/.X$d-lock" ]; do d=$((d + 1)); done
  DISP=":$d"

  own env LD_LIBRARY_PATH="$xld" "$xvb" "$DISP" -screen 0 "${KEMBED_SCREEN:-1800x1050}x24" -nolisten tcp -xkbdir /usr/share/X11/xkb >"$OUT/xvfb.log" 2>&1
  for _ in $(seq 30); do [ -e "/tmp/.X11-unix/X$d" ] && break; sleep 0.1; done
  export DISPLAY="$DISP"
  fi

  cat >"$OUT/i3.conf" <<EOF
font pango:monospace 8
new_window none
for_window [class=".*"] border none
for_window [class="(?i)kicad|pcbnew|eeschema"] floating enable
default_border none
hide_edge_borders both
ipc-socket $OUT/i3.sock
EOF
  # KEMBED_WM=openbox|xfwm4: that window manager instead of i3 (click to focus, windows placed where they ask, stacked not tiled), for a
  # suite that must hold under more than one (embed_pointer_keys_e2e); the i3-only commands then do nothing
  case "${KEMBED_WM:-i3}" in
    mutter|none) ;;
    openbox) own env DISPLAY="$DISP" XDG_RUNTIME_DIR="$OUT/run" openbox --sm-disable >"$OUT/wm.log" 2>&1; sleep 1 ;;
    # (xfwm4 reads its settings over D-Bus from xfconfd: a session bus of its own)
    xfwm4) own env DISPLAY="$DISP" XDG_RUNTIME_DIR="$OUT/run" dbus-run-session -- xfwm4 --compositor=off --sm-client-disable >"$OUT/wm.log" 2>&1; sleep 2 ;;
    *) own env DISPLAY="$DISP" XDG_RUNTIME_DIR="$OUT/run" i3 -c "$OUT/i3.conf" >"$OUT/i3.log" 2>&1
       for _ in $(seq 30); do [ -S "$OUT/i3.sock" ] && break; sleep 0.1; done ;;
  esac

  # mutter places a client where it likes at the size it asked for (1400x900, centred); i3 tiles it over the screen. Under mutter each
  # client window is maximized as it appears, so a suite sees the same pane as under i3 (KEMBED_WM_KEEP_MAX=0 leaves it as GNOME puts it)
  if [ "${KEMBED_WM:-i3}" = mutter ] && [ "${KEMBED_WM_KEEP_MAX:-1}" = 1 ]; then
    own env DISPLAY="$DISP" python3 "$KEMBED_LIB/wm_ctl.py" keep-maximized 3600 >"$OUT/wm_ctl.log" 2>&1
  fi

  export GDK_BACKEND=x11
  export GDK_SCALE=1
  if [ "${REAL_HARDWARE:-0}" != "1" ]; then
    icd=$(ls /usr/share/vulkan/icd.d/lvp_icd*.json 2>/dev/null | head -1 || true)
    export LIBGL_ALWAYS_SOFTWARE=1
    export GALLIUM_DRIVER=llvmpipe
    export LP_NUM_THREADS=2
    [ -n "$icd" ] && export VK_ICD_FILENAMES="$icd"
  fi
}

# Backplane's client window to X,Y (and W x H) as the window manager does it: i3's own command, or _NET_MOVERESIZE_WINDOW under mutter
wm_moveresize() {
  local x=$1 y=$2 w=${3:-} h=${4:-}
  if [ "${KEMBED_WM:-i3}" = mutter ]; then python3 "$KEMBED_LIB/wm_ctl.py" moveresize "$x" "$y" $w $h
  elif [ -n "$w" ]; then i3-msg -s "$OUT/i3.sock" "floating enable, resize set $w $h, move position $x $y"
  else i3-msg -s "$OUT/i3.sock" "move position $x $y"; fi
}

start_hub() {
  # software GL for the hub's KiCad unless REAL_HARDWARE=1 (then KiCad draws with the display's GPU, as for the person)
  KEMBED_SW_ENV=()
  [ "${REAL_HARDWARE:-0}" = "1" ] || KEMBED_SW_ENV=(LIBGL_ALWAYS_SOFTWARE="${LIBGL_ALWAYS_SOFTWARE:-1}" GALLIUM_DRIVER="${GALLIUM_DRIVER:-llvmpipe}" LP_NUM_THREADS="${LP_NUM_THREADS:-2}" VK_ICD_FILENAMES="${VK_ICD_FILENAMES:-}")
  HPORT=$(free_port)
  export HPORT
  local mode_env=""
  if [ "$EMBED_MODE" = "stock" ] || [ "$EMBED_MODE" = "fork" ]; then
    mode_env="$EMBED_MODE"
  fi
  # (a PYTHONPATH remote_run.sh added for the suites' own measures is not the hub's or KiCad's)
  own env ${KEMBED_PYTHONPATH_ADDED:+-u PYTHONPATH} \
    HOME="$OUT/fh" \
    XDG_CONFIG_HOME="$OUT/fh/.config" \
    XDG_CACHE_HOME="$OUT/fh/.cache" \
    XDG_DATA_HOME="$OUT/fh/.local/share" \
    XDG_RUNTIME_DIR="$OUT/run" \
    TMPDIR="$OUT/tmp" \
    DISPLAY="$DISP" \
    GDK_BACKEND=x11 \
    GDK_SCALE=1 \
    ${KEMBED_SW_ENV[@]+"${KEMBED_SW_ENV[@]}"} \
    BACKPLANE_KICAD_CLI="${KICAD_CLI:-}" \
    BACKPLANE_KICAD_EMBED_MODE="$mode_env" \
    BACKPLANE_AGENTS="$OUT/bin" \
    BACKPLANE_NO_UPDATE=1 \
    FAKE_LOG="$OUT/standin.log" \
    BP_STANDIN_MODE=stream \
    BP_STANDIN_MCPCALL_MAX="${BP_STANDIN_MCPCALL_MAX:-600}" \
    "$HUB_BIN" --home "$OUT/home" --port "$HPORT" --host 127.0.0.1 --no-tailscale --foreground >"$OUT/hub.log" 2>&1
  for _ in $(seq 80); do
    curl -s -m 1 -o /dev/null "http://127.0.0.1:$HPORT/hello" && return 0
    sleep 0.15
  done
  echo "FAIL hub did not start on port $HPORT"
  tail -n 20 "$OUT/hub.log" || true
  return 1
}

# The suites that measure pictures (lib/canvas_box.py and their own numpy and Pillow code) call this first: an interpreter without them
# fails the suite at once in one line, instead of each measure failing as if the layout were wrong (remote Linux host, embed_narrow_pane: 3
# failures a width on every branch, all `import numpy`). remote.sh's runs put ~/.cache/bp-kembed-remote/venv-numpy on PYTHONPATH there.
require_numpy() {
  local py err
  py=$(command -v python3 || echo python3)
  if ! err=$(python3 -c 'import numpy, PIL' 2>&1); then
    echo "FAIL $py ($(python3 --version 2>&1)) cannot import numpy and PIL, which this suite's picture measures need: ${err##*$'\n'}. Install them for it, or put a venv's site-packages on PYTHONPATH${PYTHONPATH:+ (PYTHONPATH is $PYTHONPATH)}"
    exit 1
  fi
}

PASS_COUNT=0
FAIL_COUNT=0
check() {
  local what=$1 good=$2 detail=${3:-}
  if [ "$good" = "1" ] || [ "$good" = "true" ]; then
    echo "PASS $what"
    PASS_COUNT=$((PASS_COUNT + 1))
  else
    echo "FAIL $what${detail:+ ($detail)}"
    FAIL_COUNT=$((FAIL_COUNT + 1))
  fi
}

# Where the keyboard is: the X focus window and its ancestors (id:name), for a log line
xfocus_chain() { python3 -c 'import ctypes,ctypes.util,os
x=ctypes.CDLL(ctypes.util.find_library("X11")); x.XOpenDisplay.restype=ctypes.c_void_p; d=ctypes.c_void_p(x.XOpenDisplay(os.environ["DISPLAY"].encode()))
w=ctypes.c_ulong(); r=ctypes.c_int(); x.XGetInputFocus(d, ctypes.byref(w), ctypes.byref(r)); f=w.value
root=ctypes.c_ulong(); par=ctypes.c_ulong(); ch=ctypes.POINTER(ctypes.c_ulong)(); n=ctypes.c_uint(); out=[]
for _ in range(8):
    nm=ctypes.c_char_p(); x.XFetchName(d, ctypes.c_ulong(f), ctypes.byref(nm)); out.append(f"{f:#x}:{(nm.value or b"").decode(errors="replace")[:30]}")
    if f < 2 or not x.XQueryTree(d, ctypes.c_ulong(f), ctypes.byref(root), ctypes.byref(par), ctypes.byref(ch), ctypes.byref(n)) or par.value in (0, root.value): break
    f = par.value
print(" < ".join(out))' 2>/dev/null; }

# The screen's picture: the root's under i3; under mutter (its rootless Xwayland's root has none) the windows' own, each where it is
screen_shot() {
  if [ "${KEMBED_WM:-i3}" = mutter ]; then python3 "$KEMBED_LIB/wm_ctl.py" screenshot "$1"; else import -window root "$1"; fi
}

shot() {
  local name=$1
  screen_shot "$OUT/shots/$name.png" 2>/dev/null || true
  xwininfo -root -tree >"$OUT/shots/$name.tree" 2>&1 || true
}

# The KiCad the hub really ran (its "kicad embed: running <version> (<argv0>)" line) against the one asked for: a mismatch fails the run.
check_runtime() {
  local ran want bin
  [ -f "$OUT/hub.log" ] || return 0
  ran=$(grep -o "kicad embed: running .*" "$OUT/hub.log" | head -1 | sed 's/^kicad embed: running //' || true) # (a suite that opens no editor has no such line)
  [ -n "$ran" ] || return 0
  want=$("${KICAD_CLI:-kicad-cli}" --version 2>/dev/null | tail -1)
  bin=$(echo "$ran" | sed -n 's/.*(\(.*\))$/\1/p' | sed 's/ = .*//') # (the hub adds " = <resolved path>, BACKPLANE_COMMIT <sha>")
  echo "RUNTIME asked ${KICAD_BIN:-?} ($want) ran $ran"
  local v=${ran%% *} same=1
  if [ -n "$want" ] && [ -n "$v" ] && [[ "$want" != *"$v"* ]] && [[ "$v" != *"$want"* ]]; then same=0; fi
  # the runtime proved, not guessed from where the program sits (lib/kicad_runtime.py): the hub may start KiCad through a view of the
  # runtime made for the computer's own loader (hostlibs.rs, e9371ff87), so argv[0] is the view's wrapper and /proc/<pid>/exe the loader.
  # The program the hub logged (a view: its recorded origin, checked against its wrapper and links), and the KiCad still running from this
  # run when there is one (its kicad.real from its command line, mapped, and the view it ran through); either naming another runtime fails
  local proof="" pid
  if [ -n "${KICAD_BIN:-}" ] && [ -n "$bin" ]; then
    proof=$(python3 "$KEMBED_LIB/kicad_runtime.py" program "$bin" "$KICAD_BIN") || same=0
    echo "RUNTIME program: $proof"
    for pid in $(pgrep -f "kicad.real" 2>/dev/null || true); do
      grep -qa "$OUT" "/proc/$pid/environ" 2>/dev/null || continue
      local p2; p2=$(python3 "$KEMBED_LIB/kicad_runtime.py" pid "$pid" "$KICAD_BIN") || same=0
      echo "RUNTIME pid $pid: $p2"; break
    done
  fi
  check "the KiCad run is the one asked for" "$same" "asked $KICAD_BIN $want, ran $ran${proof:+; $proof}"
}

finish_suite() {
  local suite_name=$1
  check_runtime
  local rv; rv=$(rss_verdict)
  if [ -n "$rv" ]; then
    local info=$(echo "$rv" | head -1) ok=$(echo "$rv" | tail -1)
    check "the client's memory stayed under ${RSS_MAX_MB:-2048} MB" "${ok%% *}" "$info"
    check "the client's memory did not grow more than ${RSS_GROWTH_MB:-768} MB over the run" "${ok##* }" "$info"
  fi
  echo "$suite_name: passed=$PASS_COUNT failed=$FAIL_COUNT artifacts=$OUT"
  # a passing run keeps its logs and shots, not the bulk: a runtime the test home installed (GBs each) and the project copy
  if [ "$FAIL_COUNT" -eq 0 ] && [ "${KEMBED_KEEP:-0}" != 1 ]; then
    rm -rf "$OUT"/home/kicad/10.* "$OUT"/home/kicad/.download* "$OUT"/home/kicad/*.tar.gz "$OUT"/home/kicad/*.zip "$OUT/proj" "$OUT/origin.git" 2>/dev/null || true
  fi
  [ "$FAIL_COUNT" -eq 0 ]
}

DRIVER_PY="$KEMBED_LIB/x11_embed_driver.py"
IPC_PY="$KEMBED_LIB/gui_ipc_probe.py"
SEED_PY="$KEMBED_LIB/seed_project.py"
HUB_RPC_MJS="$KEMBED_LIB/hub_rpc.mjs"
XINPUT_PY="$REPO_ROOT/test/cef/xinput.py"

hub_rpc() {
  local steps=${1:-[]}
  bun "$HUB_RPC_MJS" "$HPORT" "$OUT/home/token" "$steps"
}

last_kicad_report() {
  local log=$1 tag=${2:-}
  python3 - "$log" "$tag" <<'PY'
import json, sys
log_path, want_tag = sys.argv[1], sys.argv[2]
found = None
for line in open(log_path, encoding="utf-8", errors="replace"):
    if "GPUI_METRIC " not in line:
        continue
    try:
        obj = json.loads(line.split("GPUI_METRIC ", 1)[1])
    except Exception:
        continue
    if obj.get("event") != "kicad":
        continue
    if want_tag and obj.get("tag") != want_tag:
        continue
    found = obj
print(json.dumps(found or {}))
PY
}

wait_for_log() {
  local log=$1 needle=$2 tries=${3:-160}
  for _ in $(seq "$tries"); do
    if grep -Fq "$needle" "$log" 2>/dev/null; then
      return 0
    fi
    sleep 0.25
  done
  return 1
}

wait_for_ipc() {
  local sock=$1 tries=${2:-80}
  for _ in $(seq "$tries"); do
    if [ -S "$sock" ] && python3 "$IPC_PY" ping "$sock" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.2
  done
  return 1
}

wait_for_kicad_win() {
  local pid=$1 sub=$2 tries=${3:-80} xid=""
  for _ in $(seq "$tries"); do
    xid=$(python3 "$DRIVER_PY" list-windows --match "$sub" 2>/dev/null | python3 -c '
import json, sys
pid = int(sys.argv[1])
ws = json.load(sys.stdin)
good = [
    w for w in ws
    if w.get("shown") and not w.get("override_redirect")
    and w.get("w", 0) >= 180 and w.get("h", 0) >= 100
    and (w.get("pid") in (pid, 0) or "kicad" in w.get("wm_class", "").lower())
]
print(good[0]["xid"] if good else "")
' "$pid" 2>/dev/null || true)
    if [ -n "$xid" ]; then
      echo "$xid"
      return 0
    fi
    sleep 0.25
  done
  echo "DIAG timeout waiting for KiCad window '$sub' (pid=$pid); current X11 windows:" >&2
  python3 "$DRIVER_PY" list-windows >&2 || true
  return 1
}

start_container() {
  local gpui_xid=$1 x=$2 y=$3 w=$4 h=$5 tag=${6:-c1}
  local ready="$OUT/container_${tag}.ready"
  rm -f "$ready"
  python3 "$DRIVER_PY" container-daemon "$gpui_xid" "$x" "$y" "$w" "$h" "$ready" >"$OUT/container_${tag}.log" 2>&1 &
  CONTAINER_LAST_PID=$!
  track_pid "$CONTAINER_LAST_PID"
  for _ in $(seq 50); do
    if [ -s "$ready" ]; then
      CONTAINER_LAST_XID=$(head -1 "$ready" | tr -d '[:space:]')
      return 0
    fi
    sleep 0.1
  done
  return 1
}

click_win_center() {
  local target_xid=$1
  local xy
  xy=$(python3 "$DRIVER_PY" list-windows | python3 -c '
import json, sys
want = int(sys.argv[1], 0)
for w in json.load(sys.stdin):
    if w["xid_int"] == want:
        print(w["root_x"] + w["w"] // 2, w["root_y"] + w["h"] // 2)
        break
' "$target_xid")
  if [ -n "$xy" ]; then
    # shellcheck disable=SC2086
    python3 "$XINPUT_PY" click $xy
  fi
  python3 "$DRIVER_PY" focus "$target_xid" >/dev/null
}

# Click a Backplane GPUI control (e.g. "rail:Schematic", "rail:Board", "rail:3D", "ui:View", "ui:Edit")
# using its latest logged GPUI control rect + GPUI top-level window's root coordinates.
click_gpui_control() {
  local log=$1 gpui_xid=$2 ctl_id=$3
  python3 "$XINPUT_PY" chord ctrl grave 2>/dev/null || true
  sleep 0.1
  local xy
  xy=$(python3 - "$log" "$DRIVER_PY" "$gpui_xid" "$ctl_id" <<'PY'
import json, subprocess, sys
log_path, drv, gpui_xid_s, ctl_id = sys.argv[1:5]
gpui_xid = int(gpui_xid_s, 0)
rect = None
for line in open(log_path, encoding="utf-8", errors="replace"):
    if "GPUI_METRIC " not in line or '"controls"' not in line:
        continue
    try:
        obj = json.loads(line.split("GPUI_METRIC ", 1)[1])
    except Exception:
        continue
    if obj.get("event") != "controls":
        continue
    for c in obj.get("controls", []):
        if c.get("id") == ctl_id and c.get("rect"):
            rect = c["rect"]
if not rect:
    sys.exit(0)
wins = json.loads(subprocess.check_output([sys.executable, drv, "list-windows"], text=True))
gx, gy = 0, 0
for w in wins:
    if w["xid_int"] == gpui_xid:
        gx, gy = w["root_x"], w["root_y"]
        break
cx = int(round(gx + rect["x"] + rect["w"] / 2.0))
cy = int(round(gy + rect["y"] + rect["h"] / 2.0))
print(f"{cx} {cy}")
PY
)
  if [ -n "$xy" ]; then
    # shellcheck disable=SC2086
    python3 "$XINPUT_PY" click $xy
    return 0
  fi
  echo "DIAG click_gpui_control: control '$ctl_id' not found in $log" >&2
  return 1
}

# Read-only poll until Backplane's client has adopted/mapped a frame matching `sub` inside `cont_xid` and it painted.
wait_for_embedded_frame() {
  local gpui_xid=$1 cont_xid=$2 pid=$3 sub=$4 tries=${5:-160}
  local xid="" rpt="" ok=""
  for _ in $(seq "$tries"); do
    xid=$(python3 "$DRIVER_PY" list-windows --match "$sub" 2>/dev/null | python3 -c '
import json, sys
pid = int(sys.argv[1])
ws = json.load(sys.stdin)
good = [
    w for w in ws
    if w.get("shown") and not w.get("override_redirect")
    and w.get("w", 0) >= 180 and w.get("h", 0) >= 100
    and (pid == 0 or w.get("pid") in (pid, 0) or "kicad" in w.get("wm_class", "").lower())
]
print(good[0]["xid"] if good else "")
' "$pid" 2>/dev/null || true)
    if [ -n "$xid" ]; then
      rpt=$(python3 "$DRIVER_PY" report "$gpui_xid" "$cont_xid" "$xid" 2>/dev/null || echo "{}")
      ok=$(python3 -c 'import json,sys; r=json.loads(sys.argv[1]); print(int(bool(r.get("in_gpui_tree")) and bool(r.get("in_container")) and (r.get("native",{}).get("painted") or 0) > 20))' "$rpt" 2>/dev/null || echo 0)
      if [ "$ok" = "1" ]; then
        echo "$xid"
        return 0
      fi
    fi
    sleep 0.25
  done
  echo "DIAG timeout waiting for embedded frame '$sub' (pid=$pid cont=$cont_xid); the last report: $(echo "$rpt" | cut -c1-2500); current X11 windows:" >&2
  python3 "$DRIVER_PY" list-windows >&2 || true
  [ -n "$xid" ] && import -window "$xid" "$OUT/timeout_frame.png" 2>/dev/null || true
  return 1
}

# Stock KiCad 10.0.7 returns AS_UNHANDLED for GetDocumentModifiedState (added in 10.99-bp),
# but prefixes _NET_WM_NAME with '*' when dirty. Support both seamlessly.
is_doc_modified() {
  local sock=$1 kind=$2 win_xid=$3
  local ipc_res
  ipc_res=$(python3 "$IPC_PY" modified "$sock" "$kind" 2>/dev/null || echo '{"unhandled":true}')
  python3 - "$ipc_res" "$DRIVER_PY" "$win_xid" <<'PY'
import json, subprocess, sys
res = json.loads(sys.argv[1])
if not res.get("unhandled"):
    print(1 if res.get("modified") else 0)
    sys.exit(0)
drv, xid = sys.argv[2], int(sys.argv[3], 0)
wins = json.loads(subprocess.check_output([sys.executable, drv, "list-windows"], text=True))
for w in wins:
    if w["xid_int"] == xid:
        print(1 if w.get("title", "").lstrip().startswith("*") else 0)
        sys.exit(0)
print(0)
PY
}

# The client's controls now (the latest snapshot): this one's middle
ctl_at() { python3 - "$OUT/client.log" "$1" <<'PY'
import json, sys
last = None
for l in open(sys.argv[1], errors="ignore"):
    if "GPUI_METRIC " in l and '"controls":[' in l:
        try: last = json.loads(l.split("GPUI_METRIC ", 1)[1])["controls"]
        except Exception: pass
c = next((c for c in (last or []) if c.get("id") == sys.argv[2] and c.get("rect")), None)
print(f'{int(c["rect"]["x"] + c["rect"]["w"] / 2)} {int(c["rect"]["y"] + c["rect"]["h"] / 2)}' if c else "")
PY
}

# A click on a control the window drew: its rect from the latest `controls` or `rects` metric
ctl() {
  local xy; xy=$(python3 - "$OUT/client.log" "$DRIVER_PY" "$GPUI_XID" "$1" "${3:-0}" <<'PY'
import json, subprocess, sys
log, drv, gx_s, cid, dx = sys.argv[1:6]
rect = None
for line in open(log, encoding="utf-8", errors="replace"):
    if "GPUI_METRIC " not in line or cid not in line: continue
    try: o = json.loads(line.split("GPUI_METRIC ", 1)[1])
    except Exception: continue
    for c in (o.get("controls") or []) + (o.get("rects") or []):
        if c.get("id") == cid: rect = c.get("rect") or c
if not rect: sys.exit(0)
gid = int(gx_s, 0); gx = gy = 0
for w in json.loads(subprocess.check_output([sys.executable, drv, "list-windows"], text=True)):
    if w["xid_int"] == gid: gx, gy = w["root_x"], w["root_y"]; break
print(int(gx + rect["x"] + rect["w"] / 2 + float(dx)), int(gy + rect["y"] + rect["h"] / 2))
PY
)
  [ -n "$xy" ] || { echo "DIAG ctl: '$1' not drawn"; return 1; }
  # shellcheck disable=SC2086
  python3 "$XINPUT_PY" click $xy; sleep "${2:-1.5}"
}
