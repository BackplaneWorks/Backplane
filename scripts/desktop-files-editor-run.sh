#!/bin/sh
# Real screenshots of the GPUI Files tab's explorer, editor and viewers: the Rust hub alone on a temp home with a git project (a changed
# Rust file, a 2400-row BOM, Markdown, a picture, a 2-page PDF, a video, a deep tree and long names), stand-in agents only, an isolated
# Xvfb display. The client follows test/files/files-editor-script.json and takes its own shots (`files: shot:PATH`). Dark, then light.
# DRAG=1: dark only, the client just shows the Files tab and test/files/xdnd-row.py drags the rendered `BOM #2 100%.csv` row (real X
# input) onto an independent GTK3 window, which must receive that file's exact URI (OUTDIR/drag.log, a shot mid-drag).
# usage: BP_TMP=… [DRAG=1] desktop-files-editor-run.sh CLIENT_BIN HUB_BIN ASSETS_DIR OUTDIR
set -eu
ME=$(cd "$(dirname "$0")/.." && pwd)
CLIENT=$1; HUBBIN=$2; ASSETS=$3; OUT=$4
X=${BP_XVFB_ROOT:-/data/kicad-test/tools/xvfb/root}
PORT=${GPUI_PORT:-3843}; DISP=${GPUI_DISP:-:67}
[ -x "$CLIENT" ] && [ -x "$HUBBIN" ] || { echo "need CLIENT_BIN and HUB_BIN"; exit 2; }
[ -x "$X/usr/bin/Xvfb" ] || { echo "no Xvfb under $X (set BP_XVFB_ROOT)"; exit 2; }
[ ! -e /tmp/.X11-unix/X${DISP#:} ] || { echo "display $DISP is in use (set GPUI_DISP=:6N)"; exit 2; }
R=$(mktemp -d "${BP_TMP:?set BP_TMP}/gpui-files-ed-XXXXXX"); P=$R/proj; mkdir -p "$OUT"
python3 - "$P" "$ME/test/files/fixtures" <<'PY'
import os, sys, shutil, subprocess
P, FIX = sys.argv[1], sys.argv[2]
def w(rel, s):
    os.makedirs(os.path.dirname(os.path.join(P, rel)) or P, exist_ok=True); open(os.path.join(P, rel), 'w').write(s)
RUST = '''//! Motor control loop for the gimbal driver.
use core::cmp::min;

/// Over-current trip, mA.
pub const TRIP_MA: u32 = 4_200;
pub const MAX_DUTY: u32 = 950;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State { Idle, Running { duty: u32 }, Fault(&'static str) }

/// One control step: the next state from the measured phase current.
pub fn step(s: State, current_ma: u32) -> State {
    match s {
        State::Running { duty } if current_ma > TRIP_MA => State::Fault("over-current"),
        State::Running { duty } => State::Running { duty: min(duty + 10, MAX_DUTY) },
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trips_on_over_current() {
        assert_eq!(step(State::Running { duty: 500 }, 5_000), State::Fault("over-current"));
    }
}
'''
w('firmware/src/motor.rs', RUST)
w('firmware/src/drivers/pwm/timer_configuration_for_the_three_phase_center_aligned_mode.rs', '// center-aligned PWM\npub fn arr(f_pwm: u32) -> u32 { 170_000_000 / (2 * f_pwm) }\n')
w('firmware/Cargo.toml', '[package]\nname = "driver"\nversion = "0.3.0"\nedition = "2021"\n\n[dependencies]\ncortex-m = "0.7"\n')
w('README.md', '# Motor driver board\n\nA 3-phase BLDC driver for the **gimbal** axis: STM32G4, DRV8316 and a 24 V input.\n\n## Bring-up checklist\n\n- [x] 24 V rail current-limited to 200 mA\n- [ ] Check the gate drive waveform on phase A\n- [ ] Run `cargo test` on the fault latch\n\n> The fault latch trips at **4.2 A**: see `firmware/src/motor.rs`.\n\n```sh\nprobe-rs run --chip STM32G431CBUx target/release/driver\n```\n')
kinds = [('R', 'Resistor', ['10k', '4.7k', '100', '1k', '220', '47k']), ('C', 'Capacitor', ['100nF', '4.7uF', '10uF', '1uF', '22pF']), ('U', 'IC', ['STM32G431CBU6', 'DRV8316', 'TPS62933', 'INA240A2']), ('D', 'Diode', ['SS34', 'BAT54', 'LED green']), ('Q', 'MOSFET', ['AO3400', 'BSC0902NS'])]
rows = ['Reference,Value,Footprint,Description,Qty,MPN,Unit price']
for i in range(2400):
    p, d, vals = kinds[i % 5]; v = vals[(i * 7) % len(vals)]
    fp = 'Package_QFN:QFN-48' if p == 'U' else 'Capacitor_SMD:C_0402_1005Metric' if p == 'C' else 'Resistor_SMD:R_0402_1005Metric'
    rows.append(f'{p}{i // 5 + 1},{v},{fp},"{d}, {v}, automotive grade, -40 to 125 C",{1 + i % 4},{p}{1000 + i * 13},{0.002 + (i % 17) * 0.011:.4f}')
w('mfg/bom.csv', '\n'.join(rows) + '\n')
w('docs/bring-up.md', '# Bring-up\n\nSee README.\n')
w('BOM #2 100%.csv', 'Ref,Qty\nR1,2\n')
for e in ['kicad_pcb', 'kicad_sch']: shutil.copy(os.path.join(FIX, 'plot', 'ecc83-pp.' + e), os.path.join(P, 'ecc83-pp.' + e))
w('ecc83-pp.kicad_pro', '{}'); os.makedirs(os.path.join(P, 'mech'), exist_ok=True); shutil.copy(os.path.join(FIX, 'mesh', 'bracket.step'), os.path.join(P, 'mech', 'bracket.step'))
os.makedirs(os.path.join(P, 'renders'), exist_ok=True); os.makedirs(os.path.join(P, 'docs/datasheets'), exist_ok=True)
subprocess.check_call(['convert', '-size', '960x640', 'gradient:#1e3a5f-#0d1b2a', '-fill', '#5fb3ff', '-draw', 'circle 480,320 480,140', '-fill', 'white', '-pointsize', '44', '-gravity', 'center', '-annotate', '0', 'render 01', os.path.join(P, 'renders/turntable-01.png')])
t = os.path.dirname(P)
subprocess.check_call(['convert', '-size', '612x792', 'xc:white', '-fill', '#222', '-pointsize', '28', '-annotate', '+60+100', 'DRV8316 datasheet', '-pointsize', '14', '-annotate', '+60+140', '3-phase smart gate driver, page 1', os.path.join(t, 'p1.png')])
subprocess.check_call(['convert', '-size', '612x792', 'xc:white', '-fill', '#222', '-pointsize', '18', '-annotate', '+60+100', 'Page 2: pin configuration', os.path.join(t, 'p2.png')])
subprocess.check_call(['convert', os.path.join(t, 'p1.png'), os.path.join(t, 'p2.png'), os.path.join(P, 'docs/datasheets/drv8316.pdf')])
subprocess.check_call(['ffmpeg', '-loglevel', 'error', '-f', 'lavfi', '-i', 'testsrc=size=640x360:rate=24', '-t', '3', '-pix_fmt', 'yuv420p', os.path.join(P, 'renders/turntable.mp4')])
env = dict(os.environ, GIT_AUTHOR_NAME='f', GIT_AUTHOR_EMAIL='f@x', GIT_COMMITTER_NAME='f', GIT_COMMITTER_EMAIL='f@x')
g = lambda *a: subprocess.check_call(['git', *a], cwd=P, env=env)
w('.gitignore', 'target/\n'); g('init', '-q'); g('add', '-A'); g('commit', '-qm', 'rev B')
w('firmware/src/motor.rs', RUST.replace('4_200', '4_500').replace('pub const MAX_DUTY: u32 = 950;', 'pub const MAX_DUTY: u32 = 940;\n/// Dead time between the high and low side, ns.\npub const DEAD_TIME_NS: u32 = 120;'))
w('docs/notes-from-the-thermal-test-on-the-bench-at-full-load.md', '# Thermal\n\n68 C at 3 A after 10 minutes.\n')
w('firmware/target/build.log', 'ok\n')
PY
mkdir -p $R/bin $R/fakehome/.cache $R/downloads $R/trash
printf '#!/bin/sh\nexec %s %s "$@"\n' "$(command -v bun)" "$ME/test/tools/claude_standin.ts" > $R/bin/claude; chmod +x $R/bin/claude
for n in codex grok muse; do printf '#!/bin/sh\nexit 1\n' > $R/bin/$n; chmod +x $R/bin/$n; done
export LC_ALL=C
THEMES=${THEMES:-'dark light'}; SCRIPT=${FILES_SCRIPT:-files-editor-script.json}; [ -n "${DRAG:-}" ] && { THEMES=dark; SCRIPT=files-drag-script.json; }
for TH in $THEMES; do
  # each theme starts from the fixture as made (the dark run saved an edit and moved a file to the Trash)
  H=$R/home-$TH; mkdir -p $H; if [ -d $R/proj.orig ]; then rm -rf $P; cp -a $R/proj.orig $P; else cp -a $P $R/proj.orig; fi
  python3 - "$H" "$P" <<'PY'
import json, sys, time
H, P = sys.argv[1], sys.argv[2]; NOW = int(time.time())
ev = [{"$": "ProjectCreated", "id": "p1", "title": "driver", "root": P, "at": NOW}, {"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "driver bring-up", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": NOW}]
open(H + "/events.jsonl", "w").write("".join(json.dumps(e, separators=(",", ":")) + "\n" for e in ev))
PY
  sed -e "s#@SHOTS@#$OUT/gpui-$TH#g" $ME/test/files/$SCRIPT > $R/script-$TH.json
  SD_NOEXP=; [ "$(systemd-run --version 2>/dev/null | awk 'NR==1{print $2}' | tr -dc '0-9')" -ge 254 ] 2>/dev/null && SD_NOEXP=--expand-environment=no
  systemd-run --user --scope $SD_NOEXP -q -- nice -n 19 sh -c '
  set -eu
  cleanup() { for f in client i3 xvfb hub; do [ -f '$R'/$f.pid ] && kill $(cat '$R'/$f.pid) 2>/dev/null || true; done; sleep 1; }
  trap cleanup EXIT INT TERM
  export BACKPLANE_AGENTS='$R'/bin BACKPLANE_NO_UPDATE=1 BP_STANDIN_MODE=stream BACKPLANE_TRASH_DIR='$R'/trash BACKPLANE_OPEN=true HOME='$R'/fakehome XDG_CACHE_HOME='$R'/fakehome/.cache XDG_CONFIG_HOME='$R'/fakehome/.config XDG_DATA_HOME='$R'/fakehome/.local
  cd '$P'
  '$HUBBIN' --home '$H' --port '$PORT' --host 127.0.0.1 --no-tailscale --foreground > '$R'/hub-'$TH'.log 2>&1 &
  echo $! > '$R'/hub.pid; sleep 5
  LD_LIBRARY_PATH='$X'/usr/lib/x86_64-linux-gnu '$X'/usr/bin/Xvfb '$DISP' -screen 0 1440x900x24 -nolisten tcp -xkbdir /usr/share/X11/xkb > '$R'/xvfb.log 2>&1 &
  echo $! > '$R'/xvfb.pid; sleep 2
  printf "font pango:monospace 8\nnew_window none\nfor_window [class=\".*\"] border none\ndefault_border none\nhide_edge_borders both\nipc-socket '$R'/i3.sock\n" > '$R'/i3.conf
  mkdir -p -m 700 '$R'/run
  XDG_RUNTIME_DIR='$R'/run DISPLAY='$DISP' i3 -c '$R'/i3.conf > '$R'/i3.log 2>&1 &
  echo $! > '$R'/i3.pid; sleep 1
  export DISPLAY='$DISP' VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json LP_NUM_THREADS=2 BACKPLANE_GPUI_ASSETS='$ASSETS' BACKPLANE_GPUI_DOWNLOADS='$R'/downloads
  '$CLIENT' --url http://127.0.0.1:'$PORT' --token-file '$H'/token --theme '$TH' --script '$R'/script-'$TH'.json --exit-after 150 > '$OUT'/'$TH'.client.log 2>&1 &
  echo $! > '$R'/client.pid
  '"${DRAG:+sleep 14; python3 $ME/test/files/xdnd-row.py \"$P/BOM #2 100%.csv\" 500 261 > $OUT/drag.log 2>&1 & sleep 4.2; import -window root $OUT/drag-mid.png; wait \$!; cat $OUT/drag.log; kill \$(cat $R/client.pid)}"'
  wait $(cat '$R'/client.pid) || true
  '
  echo "--- $TH steps"; grep -E 'GPUI_METRIC .*"event":"files"' $OUT/$TH.client.log | grep -o '"step":"[^"]*","ok":[a-z]*\(,"error":"[^"]*"\)\?' | grep -v '"ok":true' || echo "all files steps ok"
done
echo "--- trash"; find $R/trash -type f | head; echo "--- shots"; ls $OUT/*.png
echo "run dir $R"
