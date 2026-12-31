#!/usr/bin/env bash
# Verify Backplane + Backplane-eCAD works end-to-end with ZERO regular C++ KiCad installed.
# Hides system /usr/bin/kicad{,-cli} via bwrap when present, scrubs PATH/HOME/env, and runs
# Blood CLI exports + live backplane-hub RPC/MCP checks across disposable copies of real boards.
#
# Usage:
#   BACKPLANE_KICAD_BLOOD=/path/to/blood-runtime [SEXCRANDR=/path/to/sexcrandr] \
#     test/kicad_embed/blood_clean_path_e2e.sh BOARD1.kicad_pcb [BOARD2.kicad_pcb ...]
#
# Boards may also be supplied as a colon-separated list in BP_CLEAN_PATH_BOARDS.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/scripts/lib-bptmp.sh"

: "${BACKPLANE_KICAD_BLOOD:?expected BACKPLANE_KICAD_BLOOD runtime dir}"
HUB_BIN="${HUB_BIN:-$root/native/host/target/debug/backplane-hub}"
test -x "$HUB_BIN" || { echo "missing backplane-hub binary: $HUB_BIN" >&2; exit 2; }
bun_bin=$(command -v bun || printf "%s" "$HOME/.bun/bin/bun")
test -x "$bun_bin" || { echo "bun required" >&2; exit 2; }

# Re-exec inside bwrap if system C++ KiCad binaries or stock data/config dirs exist so even
# hardcoded /usr/bin/kicad-cli or /usr/share/kicad lookups cannot see regular KiCad (unless
# BP_CLEAN_PATH_ALLOW_STOCK_KICAD=1, which tests that Blood is still selected and never silently
# dropped when stock KiCad is present on the machine).
if [[ -z ${BP_CLEAN_PATH_WRAPPED:-} && -z ${BP_CLEAN_PATH_ALLOW_STOCK_KICAD:-} ]]; then
    bwrap_args=()
    for bin in /usr/bin/kicad /usr/bin/kicad-cli /usr/local/bin/kicad /usr/local/bin/kicad-cli; do
        if [[ -e "$bin" ]]; then
            bwrap_args+=(--ro-bind /dev/null "$bin")
        fi
    done
    for kdir in /usr/share/kicad /usr/local/share/kicad "$HOME/.config/kicad"; do
        if [[ -d "$kdir" ]]; then
            bwrap_args+=(--tmpfs "$kdir")
        fi
    done
    if ((${#bwrap_args[@]} > 0)); then
        command -v bwrap >/dev/null || { echo "bwrap required to hide system KiCad binaries/data" >&2; exit 2; }
        exec bwrap --dev-bind / / "${bwrap_args[@]}" -- \
            env BP_CLEAN_PATH_WRAPPED=1 "$0" "$@"
    fi
fi

# Resolve board list from positional arguments or colon-separated BP_CLEAN_PATH_BOARDS (never mutate originals).
boards=()
if (($# > 0)); then
    for b in "$@"; do
        boards+=("$(realpath "$b")")
    done
elif [[ -n ${BP_CLEAN_PATH_BOARDS:-} ]]; then
    IFS=':' read -r -a _env_boards <<<"$BP_CLEAN_PATH_BOARDS"
    for cand in "${_env_boards[@]}"; do
        [[ -n "$cand" ]] && boards+=("$(realpath "$cand")")
    done
fi
((${#boards[@]} > 0)) || { echo "no boards provided (pass BOARD.kicad_pcb args or set BP_CLEAN_PATH_BOARDS)" >&2; exit 2; }

# Locate Blood CLI inside BACKPLANE_KICAD_BLOOD.
blood_cli=""
for cand in "$BACKPLANE_KICAD_BLOOD/bin/blood-kicad-cli" "$BACKPLANE_KICAD_BLOOD/blood-kicad-cli"; do
    if [[ -x "$cand" ]]; then
        blood_cli="$cand"
        break
    fi
done
test -n "$blood_cli" || { echo "no blood-kicad-cli in $BACKPLANE_KICAD_BLOOD" >&2; exit 2; }

# Create isolated sandbox dir in $BP_TMP.
out=$(mktemp -d "$BP_TMP/blood-clean-path.XXXXXXXX")
echo "Clean-PATH E2E artifacts: $out"
mkdir -m700 "$out"/{home,hub,run,agents,boards,cli-out}

# Clean PATH: only standard minimal dirs + bun dir, verifying no kicad/kicad-cli exists on PATH.
clean_path="/usr/bin:/bin:$(dirname "$bun_bin")"
export PATH="$clean_path"
export HOME="$out/home"
export XDG_CONFIG_HOME="$out/home/.config"
export XDG_DATA_HOME="$out/home/.local/share"
export XDG_RUNTIME_DIR="$out/run"
export BACKPLANE_AGENTS="$out/agents"
export BACKPLANE_NO_UPDATE=1
export BACKPLANE_VAULT_KEYRING=file
export BACKPLANE_ORDER_SERVER="http://127.0.0.1:9"
export BP_WEB_STANDIN="$root/test/tools/claude_standin.ts"
unset BACKPLANE_KICAD_CLI KICAD_CLI BACKPLANE_KICAD_ENGINE BLOOD_KICAD_BRIDGE KICAD_BLOOD_LIB \
      BACKPLANE_STEP2GLB \
      KICAD_STOCK_DATA_HOME KICAD_SYMBOL_DIR KICAD_FOOTPRINT_DIR KICAD_USER_TEMPLATE_DIR \
      KICAD9_SYMBOL_DIR KICAD9_FOOTPRINT_DIR KICAD10_SYMBOL_DIR KICAD10_FOOTPRINT_DIR

# Optional backplane-step2glb binary for packaged-layout GLB helper discovery check.
step2glb_bin="${STEP2GLB_BIN:-}"
if [[ -z "$step2glb_bin" ]]; then
    for cand in \
        "$(dirname "$BACKPLANE_KICAD_BLOOD")/backplane-step2glb" \
        "$(dirname "$HUB_BIN")/backplane-step2glb" \
        "$root/native/step2glb/build/backplane-step2glb"; do
        if [[ -x "$cand" ]]; then
            step2glb_bin="$cand"
            break
        fi
    done
fi

# Optional SexyRendr bundle wiring.
has_sexcrandr=0
if [[ -n ${SEXCRANDR:-} && -x "$SEXCRANDR/backplane-sexcrandr" ]]; then
    export BACKPLANE_SEXCRANDR="$SEXCRANDR/backplane-sexcrandr"
    export SEXCRANDR_ASSETS_DIR="$SEXCRANDR/sexcrandr-assets"
    if [[ -f "$root/deploy/sexcrandr/cli.py" ]]; then
        export BACKPLANE_SEXCRANDR_PREP="$root/deploy/sexcrandr/cli.py"
    elif [[ -f "$SEXCRANDR/sexcrandr-py/cli.py" ]]; then
        export BACKPLANE_SEXCRANDR_PREP="$SEXCRANDR/sexcrandr-py/cli.py"
    fi
    if [[ -x "$SEXCRANDR/sexcrandr-venv/bin/python" ]]; then
        export BACKPLANE_SEXCRANDR_PYTHON="$SEXCRANDR/sexcrandr-venv/bin/python"
    fi
    has_sexcrandr=1
fi

# 1. Assert ZERO regular C++ KiCad binaries are reachable (or in stock-present mode, record stock presence).
if [[ -z ${BP_CLEAN_PATH_ALLOW_STOCK_KICAD:-} ]]; then
    for prog in kicad-cli kicad; do
        if found=$(command -v "$prog" 2>/dev/null) && [[ -f "$found" && -x "$found" ]]; then
            echo "FAIL: $prog still reachable on PATH: $found" >&2
            exit 1
        fi
        if "$prog" --version >/dev/null 2>&1; then
            echo "FAIL: $prog --version unexpectedly succeeded" >&2
            exit 1
        fi
    done
    if [[ -f /usr/bin/kicad-cli || -f /usr/bin/kicad ]]; then
        echo "FAIL: /usr/bin/kicad-cli or /usr/bin/kicad is still a regular file" >&2
        exit 1
    fi
    if [[ -d /usr/share/kicad/footprints || -d /usr/share/kicad/symbols ]]; then
        echo "FAIL: /usr/share/kicad stock libraries are still visible" >&2
        exit 1
    fi
    echo "PASS: zero regular C++ KiCad binaries or stock data reachable (PATH=$PATH)"
else
    echo "INFO: BP_CLEAN_PATH_ALLOW_STOCK_KICAD=1 (verifying Blood wins even with stock KiCad present)"
fi

# Stand-in agent for MCP tool calls (viewer_render, kicad_edit, sexcrandr_render).
cat >"$out/agents/claude" <<'SH'
#!/bin/sh
exec bun "$BP_WEB_STANDIN" "$@"
SH
chmod 0700 "$out/agents/claude"

# Copy each board to disposable scratch directory.
declare -a board_ids=()
declare -a board_dirs=()
declare -a board_pcbs=()
declare -a board_schs=()
idx=0
for b in "${boards[@]}"; do
    idx=$((idx + 1))
    bdir=$(dirname "$b")
    bname=$(basename "$b" .kicad_pcb)
    dst="$out/boards/b${idx}_${bname}"
    mkdir -p "$dst"
    rsync -a --exclude='.git' --exclude='~*' --exclude='*.lck' --exclude='*-backups' \
        --include='*/' --include='*.kicad_pro' --include='*.kicad_pcb' --include='*.kicad_sch' \
        --include='*.kicad_prl' --include='*.kicad_sym' --include='*.kicad_mod' \
        --include='*.step' --include='*.stp' --include='*.STEP' --include='*.STP' \
        --include='fp-lib-table' --include='sym-lib-table' --include='*.fab.json' \
        --exclude='*' "$bdir/" "$dst/"
    board_ids+=("b${idx}")
    board_dirs+=("$dst")
    board_pcbs+=("$dst/$bname.kicad_pcb")
    board_schs+=("$dst/$bname.kicad_sch")
done

# Seed hub events and pick a free port.
port=$(python3 - "$out" "${board_dirs[@]}" <<'PY'
import json, os, socket, sys, time
out = sys.argv[1]
dirs = sys.argv[2:]
now = int(time.time() * 1000)
with open(os.path.join(out, 'hub', 'events.jsonl'), 'w') as f:
    for i, d in enumerate(dirs, 1):
        name = os.path.basename(d)
        for ev in [
            {'$': 'ProjectCreated', 'id': f'p{i}', 'title': name, 'root': d, 'at': now + i*10},
            {'$': 'ThreadCreated', 'id': f't{i}', 'project': f'p{i}', 'title': f'CleanPath {name}',
             'env': 'local', 'branch': '', 'worktree': '', 'provider': 'claude', 'model': '', 'at': now + i*10 + 1},
        ]:
            print(json.dumps(ev), file=f)
with socket.socket() as s:
    s.bind(('127.0.0.1', 0))
    print(s.getsockname()[1])
PY
)

pids=()
cleanup() {
    for pid in "${pids[@]}"; do
        kill "$pid" 2>/dev/null || true
    done
}
trap cleanup EXIT

"$HUB_BIN" --home "$out/hub" --host 127.0.0.1 --port "$port" --no-tailscale --foreground >"$out/hub.log" 2>&1 &
pids+=("$!")

url="http://127.0.0.1:$port"
for _ in {1..150}; do
    if [[ -s "$out/hub/token" ]] && grep -q 'startup: .*serving' "$out/hub.log" 2>/dev/null && curl -s -o /dev/null "$url/hello"; then
        break
    fi
    sleep 0.1
done
test -s "$out/hub/token" || { echo "FAIL: hub did not start"; tail -n 40 "$out/hub.log"; exit 1; }
echo "PASS: hub started on 127.0.0.1:$port with clean PATH"

# Helper to send a single MCP tool call through the hub's data/1 WebSocket + stand-in agent
# and wait for the tool's output in the live thread stream.
cat >"$out/mcp_call.mjs" <<'JS'
import fs from 'node:fs';
const [port, tokenFile, threadId, toolName, argsJson, timeoutMsStr] = process.argv.slice(2);
const token = fs.readFileSync(tokenFile, 'utf8').trim();
const timeoutMs = Number(timeoutMsStr || 90000);
const ws = new WebSocket(`ws://127.0.0.1:${port}/ws?data=1&enc=json`, {
  headers: { Authorization: 'Bearer ' + token },
});
let next = 0;
const replies = new Map();
ws.onmessage = (e) => {
  if (typeof e.data !== 'string') return;
  const f = JSON.parse(e.data);
  if (f.t === 'reply') replies.get(f.id)?.(f);
};
await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(Error('ws open failed')); });
const rpc = (m, p) => new Promise((res, rej) => {
  const id = ++next;
  const tm = setTimeout(() => rej(Error(m + ' timed out')), 20000);
  replies.set(id, (r) => { clearTimeout(tm); replies.delete(id); res(r); });
  ws.send(JSON.stringify({ id, m, p }));
});
const evFile = tokenFile.replace(/\/token$/, '/events.jsonl');
const beforeLines = fs.existsSync(evFile) ? fs.readFileSync(evFile, 'utf8').split('\n').filter(Boolean).length : 0;
const call = JSON.stringify({ name: toolName, arguments: JSON.parse(argsJson) });
const sent = await rpc('message.send', { thread: threadId, text: 'mode:stream mcpcall:' + call });
if (!sent.ok) {
  console.log(JSON.stringify({ ok: false, detail: 'message.send failed: ' + JSON.stringify(sent) }));
  ws.close();
  process.exit(0);
}
const deadline = Date.now() + timeoutMs;
const prefix = `MCPCALL ${toolName} `;
while (Date.now() < deadline) {
  await Bun.sleep(150);
  if (!fs.existsSync(evFile)) continue;
  const lines = fs.readFileSync(evFile, 'utf8').split('\n').filter(Boolean).slice(beforeLines);
  let payload = null;
  let completed = false;
  for (const l of lines) {
    let ev; try { ev = JSON.parse(l); } catch { continue; }
    if (ev.thread !== threadId) continue;
    if (ev.$ === 'MessagePosted' && ev.role === 'assistant' && typeof ev.text === 'string' && ev.text.startsWith(prefix)) {
      payload = ev.text.slice(prefix.length);
    }
    if (ev.$ === 'TurnChanged' && (ev.state === 'completed' || ev.state === 'failed' || ev.state === 'cancelled')) {
      completed = true;
    }
  }
  if (payload !== null && completed) {
    try {
      const j = JSON.parse(payload);
      if (j.error) {
        console.log(JSON.stringify({ ok: false, detail: JSON.stringify(j.error).slice(0, 300) }));
      } else {
        const res = j.result || {};
        const isErr = Boolean(res.isError);
        const texts = (res.content || []).filter(c => c && c.type === 'text').map(c => c.text).join(' ');
        console.log(JSON.stringify({ ok: !isErr, detail: (texts || JSON.stringify(res)).slice(0, 300) }));
      }
    } catch {
      const ok = !payload.includes('\\"error\\"') && (
        payload.includes('"isError":false')
        || payload.includes('\\"results\\"')
        || payload.includes('\\"path\\"')
        || payload.includes('\\"paths\\"')
      );
      console.log(JSON.stringify({ ok, detail: payload.slice(0, 300) }));
    }
    ws.close();
    process.exit(0);
  }
}
console.log(JSON.stringify({ ok: false, detail: 'timeout waiting for MCP tool result' }));
ws.close();
process.exit(0);
JS

# 2. Run CLI + Hub RPC + MCP verification matrix across all boards.
python3 - "$out" "$port" "$bun_bin" "$root/test/kicad_embed/lib/hub_rpc.mjs" "$blood_cli" "$has_sexcrandr" "$step2glb_bin" "${board_dirs[@]}" <<'PY'
import json, os, re, shutil, subprocess, sys, time

out, port, bun_bin, rpc_helper, blood_cli, has_sexcrandr_s, step2glb_bin = sys.argv[1:8]
board_dirs = sys.argv[8:]
has_sexcrandr = has_sexcrandr_s == "1"
token_file = os.path.join(out, "hub", "token")

# Stage a real packaged layout (<pkg>/backplane-step2glb one level above <pkg>/kicad-blood/blood-kicad-cli)
# when backplane-step2glb is available, using actual file copies so /proc/self/exe resolves inside <pkg>.
pkg_cli = ""
empty_cwd = os.path.join(out, "empty-cwd")
os.makedirs(empty_cwd, exist_ok=True)
if step2glb_bin and os.path.isfile(step2glb_bin):
    pkg_root = os.path.join(out, "pkg-layout")
    pkg_kb = os.path.join(pkg_root, "kicad-blood")
    os.makedirs(pkg_kb, exist_ok=True)
    shutil.copy2(step2glb_bin, os.path.join(pkg_root, "backplane-step2glb"))
    os.chmod(os.path.join(pkg_root, "backplane-step2glb"), 0o755)
    pkg_cli = os.path.join(pkg_kb, "blood-kicad-cli")
    shutil.copy2(blood_cli, pkg_cli)
    os.chmod(pkg_cli, 0o755)
    src_share = os.path.join(os.environ["BACKPLANE_KICAD_BLOOD"], "share")
    if os.path.isdir(src_share):
        os.symlink(src_share, os.path.join(pkg_kb, "share"))

failures = []

def record(name, ok, detail=""):
    status = "PASS" if ok else "FAIL"
    print(f"[{status}] {name}" + (f" :: {detail}" if detail else ""), flush=True)
    if not ok:
        failures.append((name, detail))

def run_cli(args, timeout=120):
    p = subprocess.run([blood_cli] + args, capture_output=True, text=True, timeout=timeout)
    return p.returncode, p.stdout, p.stderr

def rpc(method, params, timeout_ms=45000):
    steps = json.dumps([{"method": method, "params": params, "timeout_ms": timeout_ms}])
    p = subprocess.run([bun_bin, rpc_helper, port, token_file, steps], capture_output=True, text=True, timeout=timeout_ms/1000 + 15)
    for line in p.stdout.splitlines():
        if line.startswith("{"):
            return json.loads(line)
    raise RuntimeError(f"no RPC reply for {method}: stdout={p.stdout[-500:]} stderr={p.stderr[-500:]}")

def mcp_call(thread_id, name, arguments, timeout_s=90):
    p = subprocess.run(
        [bun_bin, os.path.join(out, "mcp_call.mjs"), port, token_file, thread_id, name, json.dumps(arguments), str(int(timeout_s * 1000))],
        capture_output=True, text=True, timeout=timeout_s + 20,
    )
    for line in reversed(p.stdout.splitlines()):
        if line.startswith("{"):
            res = json.loads(line)
            return bool(res.get("ok")), str(res.get("detail", ""))
    return False, f"no output: stdout={p.stdout[-300:]} stderr={p.stderr[-300:]}"

probe = rpc("kicad.probe", {})
probe_str = json.dumps(probe)
record("hub.kicad.probe", bool(probe.get("ok")), probe_str[:240])

for i, bdir in enumerate(board_dirs, 1):
    bname = os.path.basename(bdir)
    pcbs = [os.path.join(bdir, f) for f in os.listdir(bdir) if f.endswith(".kicad_pcb")]
    schs = [os.path.join(bdir, f) for f in os.listdir(bdir) if f.endswith(".kicad_sch") and os.path.splitext(f)[0] == os.path.splitext(os.path.basename(pcbs[0]))[0]]
    pcb = pcbs[0]
    sch = schs[0] if schs else ""
    cli_dir = os.path.join(out, "cli-out", bname)
    os.makedirs(cli_dir, exist_ok=True)
    tid = f"t{i}"

    # --- Blood CLI zero-bridge checks ---
    gdir = os.path.join(cli_dir, "gerbers")
    os.makedirs(gdir, exist_ok=True)
    rc, _, err = run_cli(["pcb", "export", "gerbers", "-o", gdir, pcb])
    gfiles = [f for f in os.listdir(gdir) if not f.startswith(".")]
    record(f"{bname}:cli.pcb.gerbers", rc == 0 and len(gfiles) > 0, f"rc={rc} files={len(gfiles)} {err[:140].strip()}")

    gpdir = os.path.join(cli_dir, "gerbers_params")
    os.makedirs(gpdir, exist_ok=True)
    rc, _, err = run_cli(["pcb", "export", "gerbers", "--board-plot-params", "-o", gpdir, pcb])
    gpfiles = [f for f in os.listdir(gpdir) if not f.startswith(".")]
    record(f"{bname}:cli.pcb.gerbers_board_plot_params", rc == 0 and len(gpfiles) > 0, f"rc={rc} files={len(gpfiles)} {err[:140].strip()}")

    ddir = os.path.join(cli_dir, "drill")
    os.makedirs(ddir, exist_ok=True)
    rc, _, err = run_cli(["pcb", "export", "drill", "-o", ddir, pcb])
    dfiles = [f for f in os.listdir(ddir) if not f.startswith(".")]
    record(f"{bname}:cli.pcb.drill", rc == 0 and len(dfiles) > 0, f"rc={rc} files={len(dfiles)} {err[:140].strip()}")

    pos_out = os.path.join(cli_dir, "pos.csv")
    rc, _, err = run_cli(["pcb", "export", "pos", "-o", pos_out, pcb])
    record(f"{bname}:cli.pcb.pos", rc == 0 and os.path.isfile(pos_out) and os.path.getsize(pos_out) > 0, f"rc={rc} {err[:140].strip()}")

    svg_out = os.path.join(cli_dir, "pcb.svg")
    rc, _, err = run_cli(["pcb", "export", "svg", "--mode-single", "--page-size-mode", "2", "--exclude-drawing-sheet", "-l", "F.Cu,Edge.Cuts", "-o", svg_out, pcb])
    record(f"{bname}:cli.pcb.svg", rc == 0 and os.path.isfile(svg_out) and os.path.getsize(svg_out) > 100, f"rc={rc} {err[:140].strip()}")

    pdf_out = os.path.join(cli_dir, "pcb.pdf")
    rc, _, err = run_cli(["pcb", "export", "pdf", "--no-property-popups", "-l", "F.Cu,Edge.Cuts", "-o", pdf_out, pcb])
    record(f"{bname}:cli.pcb.pdf", rc == 0 and os.path.isfile(pdf_out) and os.path.getsize(pdf_out) > 100, f"rc={rc} {err[:140].strip()}")

    assy_out = os.path.join(cli_dir, "assy_top.pdf")
    rc, _, err = run_cli([
        "pcb", "export", "pdf", "--no-property-popups", "--mode-single",
        "-l", "F.Fab,F.Courtyard,Edge.Cuts", "--black-and-white",
        "--sketch-pads-on-fab-layers", "--crossout-DNP-footprints-on-fab-layers",
        "--drill-shape-opt", "0", "--scale", "0", "-o", assy_out, pcb,
    ])
    record(f"{bname}:cli.pcb.assy_pdf", rc == 0 and os.path.isfile(assy_out) and os.path.getsize(assy_out) > 100, f"rc={rc} {err[:140].strip()}")

    step_out = os.path.join(cli_dir, "board.step")
    rc, _, err = run_cli(["pcb", "export", "step", "-o", step_out, pcb])
    record(f"{bname}:cli.pcb.step", rc == 0 and os.path.isfile(step_out) and os.path.getsize(step_out) > 100, f"rc={rc} {err[:140].strip()}")

    glb_silk = os.path.join(cli_dir, "board_silk.glb")
    rc, _, err = run_cli(["pcb", "export", "glb", "--include-silkscreen", "-o", glb_silk, pcb])
    record(f"{bname}:cli.pcb.glb_silkscreen", rc == 0 and os.path.isfile(glb_silk) and os.path.getsize(glb_silk) > 100, f"rc={rc} {err[:140].strip()}")

    glb_vias = os.path.join(cli_dir, "board_vias.glb")
    rc, _, err = run_cli(["pcb", "export", "glb", "--cut-vias-in-body", "-o", glb_vias, pcb])
    record(f"{bname}:cli.pcb.glb_cut_vias", rc == 0 and os.path.isfile(glb_vias) and os.path.getsize(glb_vias) > 100, f"rc={rc} {err[:140].strip()}")

    if pkg_cli:
        pkg_glb = os.path.join(cli_dir, "pkg_parts.glb")
        pkg_env = {k: v for k, v in os.environ.items() if k != "BACKPLANE_STEP2GLB"}
        pkg_env["PATH"] = "/usr/bin:/bin"
        p_glb = subprocess.run(
            [pkg_cli, "pcb", "export", "glb", "--subst-models", "--include-pads",
             "--include-soldermask", "--include-silkscreen", "-f", "-o", pkg_glb, pcb],
            cwd=empty_cwd, env=pkg_env, capture_output=True, text=True, timeout=180,
        )
        existing_box = []
        for line in (p_glb.stderr or "").splitlines():
            m = re.search(r"using a box for\s+(.+?)(?:\.\s+Check model data|\s*$)", line)
            if m:
                mp = m.group(1).strip().rstrip(".")
                if os.path.isfile(mp):
                    existing_box.append(mp)
        pkg_size = os.path.getsize(pkg_glb) if os.path.isfile(pkg_glb) else 0
        pkg_ok = (p_glb.returncode == 0) and (pkg_size > 100) and (len(existing_box) == 0)
        detail = f"rc={p_glb.returncode} bytes={pkg_size} existing_box={len(existing_box)}"
        if existing_box:
            detail += f" first={existing_box[0]}"
        record(f"{bname}:cli.pcb.glb_packaged_step", pkg_ok, detail)

    def stock_lib_names(kind):
        tbl = os.path.join(os.environ["BACKPLANE_KICAD_BLOOD"], "share", "kicad", "template", f"{kind}-lib-table")
        if not os.path.isfile(tbl):
            return None
        import re
        return set(re.findall(r'\(name\s+"([^"]+)"\)', open(tbl, encoding="utf-8", errors="replace").read()))

    def missing_stock_lib(viol, stock_names):
        desc = viol.get("description") or ""
        if "configuration does not include" not in desc.lower():
            return False
        if stock_names is None:
            return True
        import re
        m = re.search(r"library\s+'([^']+)'", desc)
        return (m is None) or (m.group(1) in stock_names)

    stock_fp_libs = stock_lib_names("fp")
    stock_sym_libs = stock_lib_names("sym")
    stock_all_libs = (stock_fp_libs | stock_sym_libs) if (stock_fp_libs is not None and stock_sym_libs is not None) else None

    drc_out = os.path.join(cli_dir, "drc.json")
    rc, _, err = run_cli(["pcb", "drc", "--format", "json", "-o", drc_out, pcb])
    drc_ok = rc in (0, 5) and os.path.isfile(drc_out) and os.path.getsize(drc_out) > 10
    record(f"{bname}:cli.pcb.drc", drc_ok, f"rc={rc} {err[:140].strip()}")
    if drc_ok:
        drc_j = json.load(open(drc_out, encoding="utf-8", errors="replace"))
        drc_viols = drc_j.get("violations") or []
        drc_lib_types = {"lib_footprint_issues", "lib_footprint_mismatch"}
        drc_lib = [v for v in drc_viols if v.get("type") in drc_lib_types]
        drc_missing_stock = [v for v in drc_viols if missing_stock_lib(v, stock_fp_libs)]
        zero_lib_required = (os.path.basename(pcb) == "fm1_main.kicad_pcb") or (os.environ.get("BP_CLEAN_PATH_ZERO_LIB_FINDINGS") == "1")
        if zero_lib_required:
            drc_lib_ok = len(drc_lib) == 0 and len(drc_missing_stock) == 0
        else:
            drc_lib_ok = len(drc_missing_stock) == 0
        record(f"{bname}:cli.pcb.drc_libs", drc_lib_ok,
               f"lib_findings={len(drc_lib)} missing_stock={len(drc_missing_stock)} strict={int(zero_lib_required)}")

    if sch:
        erc_out = os.path.join(cli_dir, "erc.json")
        rc, _, err = run_cli(["sch", "erc", "--format", "json", "-o", erc_out, sch])
        erc_ok = rc in (0, 5) and os.path.isfile(erc_out) and os.path.getsize(erc_out) > 10
        record(f"{bname}:cli.sch.erc", erc_ok, f"rc={rc} {err[:140].strip()}")
        if erc_ok:
            erc_j = json.load(open(erc_out, encoding="utf-8", errors="replace"))
            erc_viols = [v for s in (erc_j.get("sheets") or []) for v in (s.get("violations") or [])]
            erc_lib_types = {"lib_symbol_issues", "lib_symbol_mismatch", "footprint_link_issues"}
            erc_lib = [v for v in erc_viols if v.get("type") in erc_lib_types]
            erc_missing_stock = [v for v in erc_viols if missing_stock_lib(v, stock_all_libs)]
            zero_lib_required = (os.path.basename(pcb) == "fm1_main.kicad_pcb") or (os.environ.get("BP_CLEAN_PATH_ZERO_LIB_FINDINGS") == "1")
            if zero_lib_required:
                erc_lib_ok = len(erc_lib) == 0 and len(erc_missing_stock) == 0
            else:
                erc_lib_ok = len(erc_missing_stock) == 0
            record(f"{bname}:cli.sch.erc_libs", erc_lib_ok,
                   f"lib_findings={len(erc_lib)} missing_stock={len(erc_missing_stock)} strict={int(zero_lib_required)}")

        sch_svg_dir = os.path.join(cli_dir, "sch_svg")
        os.makedirs(sch_svg_dir, exist_ok=True)
        rc, _, err = run_cli(["sch", "export", "svg", "-o", sch_svg_dir, sch])
        svgs = [f for f in os.listdir(sch_svg_dir) if f.endswith(".svg")]
        record(f"{bname}:cli.sch.svg", rc == 0 and len(svgs) > 0, f"rc={rc} svgs={len(svgs)} {err[:140].strip()}")

        sch_pdf = os.path.join(cli_dir, "sch.pdf")
        rc, _, err = run_cli(["sch", "export", "pdf", "-o", sch_pdf, sch])
        record(f"{bname}:cli.sch.pdf", rc == 0 and os.path.isfile(sch_pdf) and os.path.getsize(sch_pdf) > 100, f"rc={rc} {err[:140].strip()}")

        bom_out = os.path.join(cli_dir, "bom.csv")
        rc, _, err = run_cli(["sch", "export", "bom", "-o", bom_out, sch])
        record(f"{bname}:cli.sch.bom", rc == 0 and os.path.isfile(bom_out) and os.path.getsize(bom_out) > 10, f"rc={rc} {err[:140].strip()}")

        bom_lbl = os.path.join(cli_dir, "bom_labels.csv")
        rc, _, err = run_cli(["sch", "export", "bom", "--labels", "Reference,Value,Footprint,Qty", "-o", bom_lbl, sch])
        record(f"{bname}:cli.sch.bom_labels", rc == 0 and os.path.isfile(bom_lbl) and os.path.getsize(bom_lbl) > 10, f"rc={rc} {err[:140].strip()}")

    # --- Hub RPC scene checks ---
    pcb_scene = rpc("kicad.blood.scene", {"root": bdir, "path": pcb})
    pcb_items = len((pcb_scene.get("result") or {}).get("items") or [])
    record(f"{bname}:hub.pcb.scene", bool(pcb_scene.get("ok")) and pcb_items > 0, f"items={pcb_items} err={pcb_scene.get('error','')}")

    if sch:
        sch_scene = rpc("kicad.blood.scene", {"root": bdir, "path": sch})
        sch_items = len((sch_scene.get("result") or {}).get("items") or [])
        record(f"{bname}:hub.sch.scene", bool(sch_scene.get("ok")) and sch_items > 0, f"items={sch_items} err={sch_scene.get('error','')}")

    # --- Hub DRC/ERC checks.run ---
    chk_pcb = rpc("kicad.checks.run", {"path": pcb, "kind": "drc"}, timeout_ms=60000)
    record(f"{bname}:hub.checks.drc", bool(chk_pcb.get("ok")), str(chk_pcb.get("error", ""))[:160])

    if sch:
        chk_sch = rpc("kicad.checks.run", {"path": sch, "kind": "erc"}, timeout_ms=60000)
        record(f"{bname}:hub.checks.erc", bool(chk_sch.get("ok")), str(chk_sch.get("error", ""))[:160])

    # --- MCP viewer_render (2D PCB + SCH) ---
    ok_vr, detail_vr = mcp_call(tid, "viewer_render", {"path": pcb, "width": 640, "inline": False})
    record(f"{bname}:mcp.viewer_render.pcb", ok_vr, str(detail_vr)[:160])
    if sch:
        ok_vrs, detail_vrs = mcp_call(tid, "viewer_render", {"path": sch, "width": 640, "inline": False})
        record(f"{bname}:mcp.viewer_render.sch", ok_vrs, str(detail_vrs)[:160])

    # --- MCP kicad_edit (find footprints, symbols, zones) ---
    ok_fp, detail_fp = mcp_call(tid, "kicad_edit", {"path": pcb, "ops": [{"find": {"kind": "footprint", "limit": 5}}]})
    record(f"{bname}:mcp.kicad_edit.find_footprint", ok_fp, str(detail_fp)[:160])
    if sch:
        ok_sym, detail_sym = mcp_call(tid, "kicad_edit", {"path": sch, "ops": [{"find": {"kind": "symbol", "limit": 5}}]})
        record(f"{bname}:mcp.kicad_edit.find_symbol", ok_sym, str(detail_sym)[:160])
    ok_zn, detail_zn = mcp_call(tid, "kicad_edit", {"path": pcb, "ops": [{"find": {"kind": "zone", "limit": 5}}]})
    record(f"{bname}:mcp.kicad_edit.find_zone", ok_zn, str(detail_zn)[:160])

    # --- 3D SexyRendr (if bundle provided) ---
    if has_sexcrandr:
        ok_3d, detail_3d = mcp_call(tid, "sexcrandr_render", {"path": pcb, "width": 512, "height": 384, "samples": 16}, timeout_s=120)
        record(f"{bname}:mcp.sexcrandr_render", ok_3d, str(detail_3d)[:160])

# Verify hub selected Blood CLI, never stock KiCad or runtime missing (check after RPCs/MCP ran).
hub_log_text = open(os.path.join(out, "hub.log"), errors="replace").read()
blood_runtime_ok = ("blood-kicad-cli" in hub_log_text) and ("runtime missing" not in hub_log_text) and ("stock KiCad" not in hub_log_text)
record("hub.blood_runtime_selected", blood_runtime_ok,
       " | ".join([l for l in hub_log_text.splitlines() if "kicad: runtime" in l][:2]) or "no kicad: runtime line in hub.log")

# Run host-parity-lead's exhaustive hub-template bridge-leak audit against the scratch boards.
bridge_script = os.path.join(os.path.dirname(rpc_helper), "..", "blood_bridge_e2e.py")
if os.path.isfile(bridge_script):
    scratch_pcbs = [os.path.join(d, f) for d in board_dirs for f in os.listdir(d) if f.endswith(".kicad_pcb")]
    bp = subprocess.run([sys.executable, bridge_script, os.environ["BACKPLANE_KICAD_BLOOD"]] + scratch_pcbs,
                        capture_output=True, text=True, timeout=300)
    tail = (bp.stdout.strip().splitlines() or [""])[-1]
    record("hub.blood_bridge_e2e", bp.returncode == 0, f"rc={bp.returncode} {tail[:200]}")

print(f"\nSummary: {len(failures)} failures")
for name, detail in failures:
    print(f"  FAIL: {name} :: {detail}")
sys.exit(1 if failures else 0)
PY
